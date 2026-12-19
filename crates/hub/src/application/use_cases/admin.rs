//! Admin control-plane use cases — read status, view/edit config, list recent
//! requests, ping a configured credential. Bound to `/admin/*` routes by the
//! framework ring; isolated here so they remain testable without an HTTP
//! transport.

use crate::application::errors::ProxyError;
use crate::application::ports::{
    ConfigRepository, QuotaPort, RequestLogReadPort, UpstreamResponse,
};
use crate::config::{
    AffinityConfig, AuthConfig, Config, CredentialConfig, ModelEntry, ModelTarget, ProviderKind,
    ProviderMode, QuotaRule, WireFormat,
};
use crate::domain::RequestRow;
use axum::http::HeaderMap;
use bytes::Bytes;
use hub_api::{
    AffinityPayload, AuthPayload, ConfigPayload, CredentialPayload, CredentialUpdateRequest,
    ModelBreakdownItemDto, ModelEntryPayload, ModelTargetPayload, ModelsSectionPayload,
    QuotaPayload, QuotaSectionPayload, RecentRequestItem, RecentRequestsResponse,
    RouterSettingsPayload, SettingsPayload, StatusResponse, TestProviderResponse,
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

    pub async fn execute(&self) -> Result<StatusResponse, ProxyError> {
        let total = self.read.total_count().await?;
        let by_provider = self.read.count_by_provider().await?;
        let by_status = self.read.count_by_status().await?;
        let translations = self.read.count_translations().await?;
        let now_ms = now_epoch_ms();
        let uptime_seconds = ((now_ms - self.started_at_ms) / 1000).max(0) as u64;
        let cfg = self.config.read().expect("config rwlock poisoned");
        Ok(StatusResponse {
            started_at_ms: self.started_at_ms,
            uptime_seconds,
            total_requests: total,
            requests_by_provider: by_provider,
            requests_by_status: by_status,
            affinity: hub_api::AffinityStatus {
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

    pub async fn execute(
        &self,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<RecentRequestsResponse, ProxyError> {
        let n = limit.unwrap_or(self.default_limit).clamp(1, 500);
        let o = offset.unwrap_or(0);
        let rows = self.read.recent(n, o).await?;
        let total_count = self.read.total_count().await?;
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

    pub async fn execute(
        &self,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<hub_api::UsageSummaryResponse, ProxyError> {
        if from_ms > to_ms {
            return Err(ProxyError::BadRequest("from must be <= to".into()));
        }
        let s = self.read.summarize(from_ms, to_ms).await?;
        Ok(hub_api::UsageSummaryResponse {
            from_ms: s.from_ms,
            to_ms: s.to_ms,
            daily: s
                .daily
                .into_iter()
                .map(|d| hub_api::DailyUsageRow {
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
                .map(|m| hub_api::ModelUsageRow {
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
    container_managed: bool,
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
            container_managed: false,
        }
    }

    /// Refuse port and DB-path changes: the container fixes them.
    pub fn container_managed(mut self, managed: bool) -> Self {
        self.container_managed = managed;
        self
    }

    /// Validate, persist to the config repository, swap in-memory config,
    /// then rebuild the live provider tree so subsequent requests use the new
    /// config without requiring a daemon restart.
    pub async fn execute(&self, payload: ConfigPayload) -> Result<(), ProxyError> {
        let _gate = self.live.config_gate().lock().await;
        let current = self.config.read().expect("config rwlock poisoned").clone();
        if self.container_managed {
            refuse_container_field_changes(&config_to_payload(&current), &payload)?;
        }
        commit_gated(
            &self.config,
            &current,
            payload,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
        )
        .await
        .map(|_| ())
    }
}

/// In a container the listen port comes from `CLI_ROUTER_PORT` and the DB
/// paths must stay inside the bind mount, so a saved change would either do
/// nothing or point the proxy at a file outside the mount after a restart.
fn refuse_container_field_changes(
    current: &ConfigPayload,
    next: &ConfigPayload,
) -> Result<(), ProxyError> {
    let changed = |cur: &Option<String>, new: &Option<String>| new.is_some() && new != cur;
    if next.port != current.port
        || changed(&current.proxy_db, &next.proxy_db)
        || changed(&current.pricing_db, &next.pricing_db)
    {
        return Err(ProxyError::BadRequest(
            "port and database paths are managed by the container and cannot be changed here"
                .into(),
        ));
    }
    Ok(())
}

/// Turn `payload` into a `Config`, validate, persist, hot-reload, then install
/// it in `config`. Callers hold the [`ConfigGate`] for the whole call (and
/// read `current` under it) so a background token refresh can't interleave
/// between read and commit.
///
/// A reload failure is surfaced to the caller; the persisted config is
/// already updated but the live provider (and `config`) keep the previous one.
///
/// [`ConfigGate`]: crate::application::config_gate::ConfigGate
async fn commit_gated(
    config: &RwLock<Config>,
    current: &Config,
    payload: ConfigPayload,
    repo: &dyn ConfigRepository,
    live: &crate::adapters::providers::LiveProvider,
    http: &reqwest::Client,
) -> Result<Config, ProxyError> {
    let proxy_db = payload
        .proxy_db
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| current.proxy_db.clone());
    let pricing_db = payload
        .pricing_db
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| current.pricing_db.clone());
    let new_cfg = payload_to_config(payload, proxy_db, pricing_db)?;
    new_cfg
        .validate()
        .map_err(|e| ProxyError::BadRequest(format!("{e}")))?;
    repo.save(&new_cfg)
        .await
        .map_err(|e| ProxyError::BadRequest(format!("{e}")))?;
    live.reload(&new_cfg, http.clone())
        .map_err(|e| ProxyError::BadRequest(format!("provider rebuild: {e}")))?;
    *config.write().expect("config rwlock poisoned") = new_cfg.clone();
    Ok(new_cfg)
}

/// Set `credential`'s auth, persist, and hot-reload — all under the
/// [`ConfigGate`] so no other writer (background refresh, config patch) can
/// interleave. The in-memory auth is updated even if the save or reload then
/// fails, as before this was serialized.
///
/// [`ConfigGate`]: crate::application::config_gate::ConfigGate
async fn commit_credential_auth(
    config: &RwLock<Config>,
    repo: &dyn ConfigRepository,
    live: &crate::adapters::providers::LiveProvider,
    http: &reqwest::Client,
    credential: &str,
    auth: AuthConfig,
) -> Result<ConfigPayload, String> {
    let _gate = live.config_gate().lock().await;
    let updated = {
        let mut cur = config.write().expect("config rwlock poisoned");
        let prov = cur
            .credentials
            .iter_mut()
            .find(|p| p.name == credential)
            .ok_or_else(|| format!("credential '{credential}' not in current config"))?;
        prov.auth = auth;
        cur.clone()
    };
    repo.save(&updated)
        .await
        .map_err(|e| format!("save config: {e}"))?;
    live.reload(&updated, http.clone())
        .map_err(|e| format!("provider rebuild: {e}"))?;
    Ok(config_to_payload(&updated))
}

// ---- PatchConfig ----

/// One section-scoped change to the config.
#[derive(Debug, Clone)]
pub enum ConfigPatch {
    CreateCredential(CredentialPayload),
    UpdateCredential {
        name: String,
        req: CredentialUpdateRequest,
    },
    DeleteCredential(String),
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
    container_managed: bool,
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
            container_managed: false,
        }
    }

    /// Refuse port and DB-path changes: the container fixes them.
    pub fn container_managed(mut self, managed: bool) -> Self {
        self.container_managed = managed;
        self
    }

    /// Apply `patch` and return the config as it stands after the change.
    pub async fn execute(&self, patch: ConfigPatch) -> Result<ConfigPayload, ProxyError> {
        let _gate = self.live.config_gate().lock().await;
        let current_cfg = self.config.read().expect("config rwlock poisoned").clone();
        let current = config_to_payload(&current_cfg);
        let mut payload = current.clone();
        apply_patch(&mut payload, patch)?;
        if self.container_managed {
            refuse_container_field_changes(&current, &payload)?;
        }
        let new_cfg = commit_gated(
            &self.config,
            &current_cfg,
            payload,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
        )
        .await?;
        Ok(config_to_payload(&new_cfg))
    }
}

/// Everything in `payload` that names credential `name`: model targets and
/// quota rules, as human-readable labels.
fn credential_references(payload: &ConfigPayload, name: &str) -> Vec<String> {
    let models = payload
        .models
        .iter()
        .filter(|m| m.targets.iter().any(|t| t.credential == name))
        .map(|m| format!("model '{}'", m.name));
    let quota = payload
        .quota
        .iter()
        .enumerate()
        .filter(|(_, q)| q.provider == name)
        .map(|(i, _)| format!("quota rule {i}"));
    models.chain(quota).collect()
}

/// 409 when `name` is still referenced, listing every offender.
fn refuse_if_referenced(
    payload: &ConfigPayload,
    name: &str,
    action: &str,
) -> Result<(), ProxyError> {
    let refs = credential_references(payload, name);
    if refs.is_empty() {
        return Ok(());
    }
    Err(ProxyError::Conflict(format!(
        "cannot {action} credential '{name}': referenced by {}",
        refs.join(", ")
    )))
}

fn apply_patch(payload: &mut ConfigPayload, patch: ConfigPatch) -> Result<(), ProxyError> {
    match patch {
        ConfigPatch::CreateCredential(credential) => {
            if payload
                .credentials
                .iter()
                .any(|p| p.name == credential.name)
            {
                return Err(ProxyError::Conflict(format!(
                    "credential '{}' already exists",
                    credential.name
                )));
            }
            payload.credentials.push(credential);
        }
        ConfigPatch::UpdateCredential { name, req } => {
            let idx = payload
                .credentials
                .iter()
                .position(|p| p.name == name)
                .ok_or_else(|| ProxyError::BadRequest(format!("credential '{name}' not found")))?;
            if req.credential.name != name {
                if payload
                    .credentials
                    .iter()
                    .any(|p| p.name == req.credential.name)
                {
                    return Err(ProxyError::Conflict(format!(
                        "credential '{}' already exists",
                        req.credential.name
                    )));
                }
                // A rename would orphan every target naming the old name.
                refuse_if_referenced(payload, &name, "rename")?;
            }
            let slot = &mut payload.credentials[idx];
            let mut credential = req.credential;
            // Changing the kind or the auth *type* always replaces the auth
            // block, so a secret never follows a credential to another
            // upstream; `keep_stored_auth` only protects same-type secrets
            // (e.g. refreshed OAuth tokens) from a stale client copy.
            if req.keep_stored_auth
                && credential.kind == slot.kind
                && std::mem::discriminant(&credential.auth) == std::mem::discriminant(&slot.auth)
            {
                credential.auth = std::mem::take(&mut slot.auth);
            }
            *slot = credential;
        }
        ConfigPatch::DeleteCredential(name) => {
            let idx = payload
                .credentials
                .iter()
                .position(|p| p.name == name)
                .ok_or_else(|| ProxyError::BadRequest(format!("credential '{name}' not found")))?;
            refuse_if_referenced(payload, &name, "delete")?;
            payload.credentials.remove(idx);
        }
        ConfigPatch::Quota(section) => {
            payload.quota = section.quota;
        }
        ConfigPatch::Models(section) => {
            payload.models = section.models;
        }
        ConfigPatch::Settings(settings) => {
            payload.port = settings.port;
            if settings.proxy_db.is_some() {
                payload.proxy_db = settings.proxy_db;
            }
            if settings.pricing_db.is_some() {
                payload.pricing_db = settings.pricing_db;
            }
            if let Some(affinity) = settings.affinity {
                payload.affinity = affinity;
            }
            if let Some(router) = settings.router {
                payload.router = router;
            }
        }
    }
    Ok(())
}

// ---- TestCredential ----

pub struct TestCredential {
    config: Arc<RwLock<Config>>,
    http: reqwest::Client,
}

impl TestCredential {
    pub fn new(config: Arc<RwLock<Config>>, http: reqwest::Client) -> Self {
        Self { config, http }
    }

    pub async fn execute(&self, name: &str, model: &str) -> TestProviderResponse {
        // Build a one-off leaf from the *current* config so test reflects
        // the latest credentials, not a cached snapshot taken at startup.
        let prov = {
            let cfg = self.config.read().expect("config rwlock poisoned");
            let pcfg = match cfg.credentials.iter().find(|p| p.name == name) {
                Some(p) => p.clone(),
                None => {
                    return TestProviderResponse {
                        success: false,
                        status_code: None,
                        latency_ms: 0,
                        error: Some(format!("credential '{name}' is not configured")),
                    };
                }
            };
            match crate::adapters::providers::build_credential_leaf(&pcfg, self.http.clone()) {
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

    pub fn execute(&self) -> hub_api::StartOAuthResponse {
        let codes = crate::adapters::oauth::generate_pkce();
        let url = crate::adapters::oauth::build_authorize_url(&codes);
        let state_id = codes.state.clone();
        self.sessions.insert(codes);
        hub_api::StartOAuthResponse {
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
    pub async fn execute(&self) -> Result<hub_api::StartOAuthResponse, String> {
        let auth = crate::adapters::oauth::muse::start_device(&self.http, &self.endpoints)
            .await
            .map_err(|e| e.to_string())?;
        let state_id = self.sessions.insert(&auth);
        Ok(hub_api::StartOAuthResponse {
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
        req: hub_api::CompleteOAuthRequest,
    ) -> hub_api::CompleteOAuthResponse {
        use crate::adapters::oauth::muse::{PollOutcome, mint_key, poll_token};

        let fail = |error: String| hub_api::CompleteOAuthResponse {
            success: false,
            error: Some(error),
            config: None,
            pending: false,
        };
        if !self
            .config
            .read()
            .expect("config rwlock poisoned")
            .credentials
            .iter()
            .any(|p| p.name == req.credential_name)
        {
            return fail(format!(
                "credential '{}' not in current config",
                req.credential_name
            ));
        }
        let device_code = match self.sessions.device_code(&req.state_id) {
            Ok(c) => c,
            Err(e) => return fail(e.to_string()),
        };
        let account_token = match poll_token(&self.http, &self.endpoints, &device_code).await {
            Ok(PollOutcome::Approved(t)) => t,
            Ok(PollOutcome::Pending) => {
                return hub_api::CompleteOAuthResponse {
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
        match commit_credential_auth(
            &self.config,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
            &req.credential_name,
            auth,
        )
        .await
        {
            Ok(payload) => hub_api::CompleteOAuthResponse {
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

    pub fn execute(&self) -> hub_api::StartOAuthResponse {
        // For OpenAI Codex, tokens come from `~/.codex/auth.json` (written
        // by `codex login`). The user doesn't need a browser redirect —
        // they just need to run `codex login` once, then press Enter in
        // the TUI to read the cached tokens.
        let msg = match crate::adapters::oauth::openai::read_auth_json() {
            Ok(_) => "Found ~/.codex/auth.json — press Enter to use cached Codex token.",
            Err(_) => "No ~/.codex/auth.json found. Run `codex login` in your terminal first.",
        };
        hub_api::StartOAuthResponse {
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
        req: hub_api::CompleteOAuthRequest,
    ) -> hub_api::CompleteOAuthResponse {
        // Read tokens directly from `~/.codex/auth.json` (cached by `codex login`).
        let tokens = match crate::adapters::oauth::openai::read_auth_json() {
            Ok(t) => t,
            Err(e) => {
                return hub_api::CompleteOAuthResponse {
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
        match commit_credential_auth(
            &self.config,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
            &req.credential_name,
            auth,
        )
        .await
        {
            Ok(payload) => hub_api::CompleteOAuthResponse {
                pending: false,
                success: true,
                error: None,
                config: Some(payload),
            },
            Err(e) => hub_api::CompleteOAuthResponse {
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
        req: hub_api::CompleteOAuthRequest,
    ) -> hub_api::CompleteOAuthResponse {
        let codes = match self.sessions.take(&req.state_id) {
            Some(c) => c,
            None => {
                return hub_api::CompleteOAuthResponse {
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
                return hub_api::CompleteOAuthResponse {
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
        match commit_credential_auth(
            &self.config,
            self.config_repo.as_ref(),
            &self.live,
            &self.http,
            &req.credential_name,
            auth,
        )
        .await
        {
            Ok(payload) => hub_api::CompleteOAuthResponse {
                pending: false,
                success: true,
                error: None,
                config: Some(payload),
            },
            Err(e) => hub_api::CompleteOAuthResponse {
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

    pub fn execute(&self) -> hub_api::QuotaStatusListDto {
        let snapshots = self.quota.snapshot();
        hub_api::QuotaStatusListDto {
            quotas: snapshots.into_iter().map(snapshot_to_dto).collect(),
        }
    }
}

fn snapshot_to_dto(s: crate::domain::quota::QuotaSnapshot) -> hub_api::QuotaStatusDto {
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
            None => hub_api::QuotaMetricState::Unconfigured,
            Some(m) if used >= m => hub_api::QuotaMetricState::Rejecting,
            Some(_) if pct >= warn_pct => hub_api::QuotaMetricState::Warn,
            _ => hub_api::QuotaMetricState::Ok,
        };
        hub_api::QuotaMetricDto {
            used,
            max,
            pct,
            state,
        }
    };

    hub_api::QuotaStatusDto {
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
        credentials: c.credentials.iter().map(credential_to_payload).collect(),
        models: c.models.iter().map(model_to_payload).collect(),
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
        router: RouterSettingsPayload {
            num_retries: c.router.num_retries,
            request_timeout_secs: c.router.request_timeout_secs,
        },
        proxy_db: c.proxy_db.to_str().map(|s| s.to_owned()),
        pricing_db: c.pricing_db.to_str().map(|s| s.to_owned()),
    }
}

fn credential_to_payload(p: &CredentialConfig) -> CredentialPayload {
    CredentialPayload {
        name: p.name.clone(),
        kind: kind_to_str(p.kind).into(),
        mode: Some(p.mode.as_str().to_string()),
        enabled: p.mode.is_routable(),
        auth: auth_to_payload(&p.auth),
        anthropic_base_url: p.anthropic_base_url.clone(),
        openai_base_url: p.openai_base_url.clone(),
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
    }
}

fn model_to_payload(m: &ModelEntry) -> ModelEntryPayload {
    ModelEntryPayload {
        name: m.name.clone(),
        strategy: strategy_to_payload(m.strategy),
        targets: m
            .targets
            .iter()
            .map(|t| ModelTargetPayload {
                credential: t.credential.clone(),
                model: t.model.clone(),
                thinking_level: Some(t.thinking_level.as_str().to_string()),
                thinking_force: t.thinking_force,
                format: t.format.map(|f| wire_format_to_str(f).to_string()),
            })
            .collect(),
    }
}

pub(crate) fn wire_format_to_str(f: WireFormat) -> &'static str {
    match f {
        WireFormat::Anthropic => "anthropic",
        WireFormat::OpenAi => "openai",
        WireFormat::Responses => "responses",
    }
}

fn payload_to_credential(pp: CredentialPayload) -> Result<CredentialConfig, ProxyError> {
    let kind = str_to_kind(&pp.kind)?;
    let thinking_mode = match pp.thinking_mode.as_deref().map(str::trim) {
        None | Some("") | Some("split_only") => crate::config::ThinkingMode::SplitOnly,
        Some("strip_all") => crate::config::ThinkingMode::StripAll,
        Some(other) => {
            return Err(ProxyError::BadRequest(format!(
                "invalid thinking_mode '{other}' for credential '{}' (expected 'split_only' or 'strip_all')",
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
                "invalid format_mode '{other}' for credential '{}' (expected 'both', 'anthropic' or 'openai')",
                pp.name
            )));
        }
    };
    // `mode` is authoritative; `enabled` is only consulted when a client
    // that predates the field omits it.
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
                "invalid mode '{m}' for credential '{}' (expected 'enabled', 'monitor' or 'disabled')",
                pp.name
            ))
        })?,
    };
    Ok(CredentialConfig {
        name: pp.name,
        mode,
        kind,
        auth: payload_to_auth(pp.auth),
        anthropic_base_url: pp.anthropic_base_url,
        openai_base_url: pp.openai_base_url,
        format_mode,
        thinking_mode,
        max_concurrent: pp.max_concurrent,
        sanitize_empty_tools: pp.sanitize_empty_tools.unwrap_or(false),
    })
}

/// Parse one model target. The thinking level is checked against the
/// credential's offered levels later, by `validate_model_list`.
fn payload_to_target(model: &str, t: ModelTargetPayload) -> Result<ModelTarget, ProxyError> {
    let thinking_level = match t.thinking_level.as_deref().map(str::trim) {
        None | Some("") => crate::config::ThinkingLevel::Unset,
        Some(raw) => crate::config::ThinkingLevel::parse(raw).ok_or_else(|| {
            ProxyError::BadRequest(format!(
                "model '{model}': invalid thinking_level '{raw}' for credential '{}'",
                t.credential
            ))
        })?,
    };
    let format = match t.format.as_deref().map(str::trim) {
        None | Some("") => None,
        Some("anthropic") => Some(WireFormat::Anthropic),
        Some("openai") => Some(WireFormat::OpenAi),
        Some("responses") => Some(WireFormat::Responses),
        Some(other) => {
            return Err(ProxyError::BadRequest(format!(
                "model '{model}': invalid format '{other}' (expected 'anthropic', 'openai' or 'responses')"
            )));
        }
    };
    Ok(ModelTarget {
        credential: t.credential,
        model: t.model.trim().to_string(),
        // A stale `thinking_force: true` next to an `Unset` level would stay
        // invisible until the level was later set, then silently reactivate.
        thinking_force: thinking_level != crate::config::ThinkingLevel::Unset && t.thinking_force,
        thinking_level,
        format,
    })
}

fn payload_to_model(m: ModelEntryPayload) -> Result<ModelEntry, ProxyError> {
    let name = m.name.trim().to_string();
    let targets = m
        .targets
        .into_iter()
        .map(|t| payload_to_target(&name, t))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ModelEntry {
        name,
        strategy: payload_to_strategy(m.strategy),
        targets,
    })
}

fn payload_to_config(
    p: ConfigPayload,
    proxy_db: PathBuf,
    pricing_db: PathBuf,
) -> Result<Config, ProxyError> {
    let credentials = p
        .credentials
        .into_iter()
        .map(payload_to_credential)
        .collect::<Result<Vec<_>, _>>()?;
    let models = p
        .models
        .into_iter()
        .map(payload_to_model)
        .collect::<Result<Vec<_>, _>>()?;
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
        credentials,
        models,
        affinity: AffinityConfig {
            enabled: p.affinity.enabled,
            headers: p.affinity.headers,
        },
        quota,
        router: crate::config::RouterSettings {
            num_retries: p.router.num_retries,
            request_timeout_secs: p.router.request_timeout_secs,
        },
    })
}

fn strategy_to_payload(s: crate::config::RoutingStrategy) -> hub_api::RoutingStrategyPayload {
    match s {
        crate::config::RoutingStrategy::Failover => hub_api::RoutingStrategyPayload::Failover,
        crate::config::RoutingStrategy::RoundRobin => hub_api::RoutingStrategyPayload::RoundRobin,
    }
}

fn payload_to_strategy(s: hub_api::RoutingStrategyPayload) -> crate::config::RoutingStrategy {
    match s {
        hub_api::RoutingStrategyPayload::Failover => crate::config::RoutingStrategy::Failover,
        hub_api::RoutingStrategyPayload::RoundRobin => crate::config::RoutingStrategy::RoundRobin,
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
            "unknown credential kind: {other}"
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
use hub_api::{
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

    pub async fn execute(&self) -> AccountUsageResponse {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let from_ms = now_ms - 24 * 3600 * 1000;

        // Pull the live adapter map — picks up providers added at runtime.
        let adapters = self.registry.adapters();
        let fetched: Vec<(String, ProviderAccountUsageDto)> = adapters
            .iter()
            .map(|(name, adapter)| {
                let dto = match adapter.fetch_usage() {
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
                (name.clone(), dto)
            })
            .collect();

        let mut providers = Vec::with_capacity(fetched.len());
        for (name, mut dto) in fetched {
            // Enrich with per-model breakdown from proxy request log.
            match self.read.model_breakdown(&name, from_ms, now_ms).await {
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
            match self.read.monthly_cost(&name).await {
                Ok(cost) => {
                    dto.monthly_cost_usd = Some(cost);
                }
                Err(e) => {
                    tracing::debug!(error = %e, provider = %name, "monthly_cost query failed (non-fatal)");
                }
            }

            providers.push(dto);
        }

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
    #[async_trait::async_trait]
    impl RequestLogReadPort for StubRead {
        async fn total_count(&self) -> Result<u64, ProxyError> {
            Ok(self.total)
        }
        async fn count_by_provider(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
            Ok(self.by_provider.clone())
        }
        async fn count_by_status(&self) -> Result<BTreeMap<String, u64>, ProxyError> {
            Ok(self.by_status.clone())
        }
        async fn recent(&self, _: u32, _: u32) -> Result<Vec<RequestRow>, ProxyError> {
            Ok(self.rows.clone())
        }
        async fn summarize(&self, from_ms: i64, to_ms: i64) -> Result<UsageSummary, ProxyError> {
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
        async fn quota_seed(
            &self,
            _cutoff_ms: i64,
        ) -> Result<Vec<crate::application::ports::QuotaSeedRow>, ProxyError> {
            Ok(vec![])
        }
        async fn count_translations(
            &self,
        ) -> Result<crate::application::ports::TranslationCounts, ProxyError> {
            Ok(crate::application::ports::TranslationCounts::default())
        }
        async fn model_breakdown(
            &self,
            _provider: &str,
            _from_ms: i64,
            _to_ms: i64,
        ) -> Result<Vec<ModelBreakdownRow>, ProxyError> {
            Ok(vec![])
        }
        async fn monthly_cost(&self, _provider: &str) -> Result<f64, ProxyError> {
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

    #[tokio::test]
    async fn get_status_aggregates_counts() {
        let cfg = Arc::new(RwLock::new(Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            credentials: vec![],
            affinity: Default::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        }));
        let uc = GetStatus::new(stub(), 1_000, cfg, false);
        let s = uc.execute().await.unwrap();
        assert_eq!(s.total_requests, 7);
        assert_eq!(s.requests_by_provider.get("anthropic"), Some(&4));
        assert_eq!(s.requests_by_status.get("completed"), Some(&6));
        assert_eq!(s.started_at_ms, 1_000);
        assert!(s.affinity.enabled); // default is enabled
    }

    #[tokio::test]
    async fn status_reports_container_flag() {
        let cfg = Arc::new(RwLock::new(Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            credentials: vec![],
            affinity: Default::default(),
            quota: Vec::new(),
            models: vec![],
            router: Default::default(),
        }));
        let uc = GetStatus::new(stub(), 1_000, cfg, true);
        let s = uc.execute().await.unwrap();
        assert!(s.managed_by_container);
    }

    #[tokio::test]
    async fn get_recent_clamps_limit_to_max() {
        let uc = GetRecentRequests::new(stub());
        // No way to observe the clamp via the stub's fixed return, but we
        // can at least confirm it doesn't panic on extreme values.
        let _ = uc.execute(Some(0), None).await.unwrap();
        let _ = uc.execute(Some(u32::MAX), None).await.unwrap();
    }

    fn credential(name: &str, kind: ProviderKind, mode: ProviderMode) -> CredentialConfig {
        CredentialConfig {
            name: name.into(),
            mode,
            kind,
            auth: AuthConfig::Bearer { value: "k".into() },
            anthropic_base_url: None,
            openai_base_url: Some("https://example.invalid".into()),
            format_mode: crate::config::FormatMode::Both,
            thinking_mode: crate::config::ThinkingMode::SplitOnly,
            max_concurrent: None,
            sanitize_empty_tools: false,
        }
    }

    fn target(credential: &str) -> ModelTarget {
        ModelTarget {
            credential: credential.into(),
            model: "*".into(),
            thinking_level: crate::config::ThinkingLevel::Unset,
            thinking_force: false,
            format: None,
        }
    }

    fn cfg_with(credentials: Vec<CredentialConfig>, models: Vec<ModelEntry>) -> Config {
        Config {
            port: 8787,
            proxy_db: PathBuf::from("/tmp/proxy.db"),
            pricing_db: PathBuf::from("/tmp/pricing.db"),
            credentials,
            models,
            affinity: AffinityConfig::default(),
            quota: vec![],
            router: Default::default(),
        }
    }

    fn round_trip(cfg: &Config) -> Config {
        payload_to_config(
            config_to_payload(cfg),
            cfg.proxy_db.clone(),
            cfg.pricing_db.clone(),
        )
        .unwrap()
    }

    #[test]
    fn config_round_trips_credentials_models_and_router() {
        let mut t = target("kimi");
        t.model = "kimi-k3".into();
        t.thinking_level = crate::config::ThinkingLevel::High;
        t.thinking_force = true;
        t.format = Some(WireFormat::Responses);
        let mut cfg = cfg_with(
            vec![credential(
                "kimi",
                ProviderKind::Kimi,
                ProviderMode::Enabled,
            )],
            vec![ModelEntry {
                name: "smart".into(),
                strategy: crate::config::RoutingStrategy::RoundRobin,
                targets: vec![t],
            }],
        );
        cfg.router = crate::config::RouterSettings {
            num_retries: 3,
            request_timeout_secs: Some(60),
        };
        let payload = config_to_payload(&cfg);
        assert_eq!(payload.credentials[0].name, "kimi");
        let pt = &payload.models[0].targets[0];
        assert_eq!(pt.thinking_level.as_deref(), Some("high"));
        assert_eq!(pt.format.as_deref(), Some("responses"));
        assert_eq!(payload.router.num_retries, 3);

        let restored = round_trip(&cfg);
        // `AuthConfig` has no `PartialEq` (its `Debug` redacts secrets), so
        // credentials compare through their payload form.
        assert_eq!(
            config_to_payload(&restored).credentials,
            payload.credentials
        );
        assert_eq!(restored.models, cfg.models);
        assert_eq!(restored.router, cfg.router);
    }

    #[test]
    fn payload_to_config_forces_thinking_force_false_when_level_is_unset() {
        // A stale `thinking_force: true` next to `Unset` must not survive a
        // round trip: it would silently reactivate once a level was set.
        let mut t = target("kimi");
        t.thinking_force = true;
        let cfg = cfg_with(
            vec![credential(
                "kimi",
                ProviderKind::Kimi,
                ProviderMode::Enabled,
            )],
            vec![ModelEntry {
                name: "m".into(),
                strategy: Default::default(),
                targets: vec![t],
            }],
        );
        assert!(!round_trip(&cfg).models[0].targets[0].thinking_force);
    }

    #[test]
    fn payload_to_config_treats_missing_and_empty_level_as_unset() {
        for value in [None, Some(String::new())] {
            let cfg = cfg_with(
                vec![credential("z", ProviderKind::Zai, ProviderMode::Enabled)],
                vec![ModelEntry {
                    name: "m".into(),
                    strategy: Default::default(),
                    targets: vec![target("z")],
                }],
            );
            let mut payload = config_to_payload(&cfg);
            payload.models[0].targets[0].thinking_level = value;
            let restored = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap();
            assert_eq!(
                restored.models[0].targets[0].thinking_level,
                crate::config::ThinkingLevel::Unset
            );
        }
    }

    #[test]
    fn payload_to_config_rejects_unknown_target_format_and_level() {
        let cfg = cfg_with(
            vec![credential("z", ProviderKind::Zai, ProviderMode::Enabled)],
            vec![ModelEntry {
                name: "m".into(),
                strategy: Default::default(),
                targets: vec![target("z")],
            }],
        );
        let mut payload = config_to_payload(&cfg);
        payload.models[0].targets[0].format = Some("grpc".into());
        let err = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap_err();
        assert!(err.to_string().contains("grpc"), "{err}");

        let mut payload = config_to_payload(&cfg);
        payload.models[0].targets[0].thinking_level = Some("galaxy-brain".into());
        let err = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap_err();
        assert!(err.to_string().contains("galaxy-brain"), "{err}");
    }

    #[test]
    fn config_payload_preserves_thinking_mode_and_sanitize_empty_tools() {
        let mut minimax = credential("minimax", ProviderKind::Minimax, ProviderMode::Enabled);
        minimax.thinking_mode = crate::config::ThinkingMode::StripAll;
        let mut kimi = credential("kimi", ProviderKind::Kimi, ProviderMode::Enabled);
        kimi.sanitize_empty_tools = true;
        let cfg = cfg_with(vec![minimax, kimi], vec![]);
        let payload = config_to_payload(&cfg);
        assert_eq!(
            payload.credentials[0].thinking_mode.as_deref(),
            Some("strip_all")
        );
        assert_eq!(payload.credentials[1].sanitize_empty_tools, Some(true));
        assert_eq!(
            config_to_payload(&round_trip(&cfg)).credentials,
            payload.credentials
        );
    }

    #[test]
    fn payload_to_config_rejects_invalid_thinking_mode() {
        let cfg = cfg_with(
            vec![credential(
                "mm",
                ProviderKind::Minimax,
                ProviderMode::Enabled,
            )],
            vec![],
        );
        let mut payload = config_to_payload(&cfg);
        payload.credentials[0].thinking_mode = Some("garbage".into());
        let err = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap_err();
        assert!(err.to_string().contains("invalid thinking_mode"));
    }

    #[tokio::test]
    async fn get_usage_summary_maps_domain_to_dto() {
        let uc = GetUsageSummary::new(stub());
        let resp = uc.execute(0, i64::MAX).await.unwrap();
        assert_eq!(resp.from_ms, 0);
        assert_eq!(resp.to_ms, i64::MAX);
        assert_eq!(resp.daily.len(), 1);
        assert_eq!(resp.daily[0].requests, 3);
        assert_eq!(resp.models.len(), 1);
        assert_eq!(resp.models[0].model, "claude-opus-4-5");
    }

    #[tokio::test]
    async fn get_usage_summary_rejects_inverted_range() {
        let uc = GetUsageSummary::new(stub());
        let err = uc.execute(100, 50).await.unwrap_err();
        assert!(matches!(err, ProxyError::BadRequest(_)));
    }

    #[test]
    fn payload_to_config_rejects_unknown_kind() {
        let cfg = cfg_with(
            vec![credential("x", ProviderKind::Zai, ProviderMode::Enabled)],
            vec![],
        );
        let mut payload = config_to_payload(&cfg);
        payload.credentials[0].kind = "bogus".into();
        let err = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap_err();
        assert!(format!("{err}").contains("bogus"));
    }

    #[test]
    fn payload_to_config_preserves_quota_rules() {
        let mut original = cfg_with(vec![], vec![]);
        original.quota = vec![QuotaRule {
            provider: "zai".into(),
            window: "rolling:1h".into(),
            max_requests: Some(100),
            max_input_tokens: None,
            max_output_tokens: None,
            warn_pct: 80,
        }];
        let roundtripped = round_trip(&original);
        assert_eq!(roundtripped.quota.len(), 1);
        assert_eq!(roundtripped.quota[0].provider, "zai");
    }

    #[test]
    fn every_mode_survives_a_config_put_round_trip() {
        for mode in [
            ProviderMode::Enabled,
            ProviderMode::Monitor,
            ProviderMode::Disabled,
        ] {
            let cfg = cfg_with(vec![credential("c", ProviderKind::Anthropic, mode)], vec![]);
            assert_eq!(round_trip(&cfg).credentials[0].mode, mode);
        }
    }

    #[test]
    fn config_to_payload_reports_a_parked_credential_as_not_enabled() {
        let cfg = cfg_with(
            vec![credential(
                "c",
                ProviderKind::Anthropic,
                ProviderMode::Monitor,
            )],
            vec![],
        );
        let payload = config_to_payload(&cfg);
        assert_eq!(payload.credentials[0].mode.as_deref(), Some("monitor"));
        assert!(!payload.credentials[0].enabled);
    }

    #[test]
    fn a_payload_without_mode_still_honours_the_legacy_enabled_flag() {
        let cfg = cfg_with(
            vec![credential(
                "c",
                ProviderKind::Anthropic,
                ProviderMode::Enabled,
            )],
            vec![],
        );
        let mut payload = config_to_payload(&cfg);
        payload.credentials[0].mode = None;
        payload.credentials[0].enabled = false;
        let restored = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap();
        assert_eq!(restored.credentials[0].mode, ProviderMode::Disabled);
    }

    #[test]
    fn an_unknown_mode_is_rejected_instead_of_defaulting() {
        let cfg = cfg_with(
            vec![credential(
                "c",
                ProviderKind::Anthropic,
                ProviderMode::Enabled,
            )],
            vec![],
        );
        let mut payload = config_to_payload(&cfg);
        payload.credentials[0].mode = Some("paused".into());
        let err = payload_to_config(payload, PathBuf::new(), PathBuf::new()).unwrap_err();
        assert!(format!("{err:?}").contains("paused"), "{err:?}");
    }

    fn payload_with_a_referenced_credential() -> ConfigPayload {
        let mut cfg = cfg_with(
            vec![
                credential("used", ProviderKind::Zai, ProviderMode::Enabled),
                credential("free", ProviderKind::Zai, ProviderMode::Enabled),
            ],
            vec![ModelEntry {
                name: "glm-*".into(),
                strategy: Default::default(),
                targets: vec![target("used")],
            }],
        );
        cfg.quota = vec![QuotaRule {
            provider: "used".into(),
            window: "rolling:1h".into(),
            max_requests: Some(1),
            max_input_tokens: None,
            max_output_tokens: None,
            warn_pct: 80,
        }];
        config_to_payload(&cfg)
    }

    #[test]
    fn delete_of_a_referenced_credential_is_a_conflict_listing_offenders() {
        let mut payload = payload_with_a_referenced_credential();
        let err =
            apply_patch(&mut payload, ConfigPatch::DeleteCredential("used".into())).unwrap_err();
        match err {
            ProxyError::Conflict(msg) => {
                assert!(msg.contains("model 'glm-*'"), "{msg}");
                assert!(msg.contains("quota rule 0"), "{msg}");
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        assert_eq!(payload.credentials.len(), 2);

        apply_patch(&mut payload, ConfigPatch::DeleteCredential("free".into())).unwrap();
        assert_eq!(payload.credentials.len(), 1);
    }

    #[test]
    fn rename_of_a_referenced_credential_is_a_conflict() {
        let mut payload = payload_with_a_referenced_credential();
        let mut renamed = payload.credentials[0].clone();
        renamed.name = "other".into();
        let err = apply_patch(
            &mut payload,
            ConfigPatch::UpdateCredential {
                name: "used".into(),
                req: CredentialUpdateRequest {
                    credential: renamed,
                    keep_stored_auth: false,
                },
            },
        )
        .unwrap_err();
        assert!(matches!(err, ProxyError::Conflict(_)), "{err:?}");
    }

    #[test]
    fn settings_patch_updates_router_and_affinity_only_when_given() {
        let mut payload = payload_with_a_referenced_credential();
        let before_affinity = payload.affinity.clone();
        apply_patch(
            &mut payload,
            ConfigPatch::Settings(SettingsPayload {
                port: 9,
                proxy_db: None,
                pricing_db: None,
                affinity: None,
                router: Some(RouterSettingsPayload {
                    num_retries: 4,
                    request_timeout_secs: None,
                }),
            }),
        )
        .unwrap();
        assert_eq!(payload.port, 9);
        assert_eq!(payload.router.num_retries, 4);
        assert_eq!(payload.affinity, before_affinity);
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

    #[tokio::test]
    async fn get_account_usage_returns_not_supported_for_none() {
        let mut map = HashMap::new();
        map.insert(
            "anthropic".to_string(),
            Arc::new(StubAccountUsage { result: None }) as Arc<dyn AccountUsagePort>,
        );
        let uc = GetAccountUsage::new(Arc::new(map), empty_stub_read());
        let resp = uc.execute().await;
        assert_eq!(resp.providers.len(), 1);
        assert_eq!(resp.providers[0].status, ProviderUsageStatus::NotSupported);
    }

    #[tokio::test]
    async fn get_account_usage_returns_available_on_success() {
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
        let resp = uc.execute().await;
        assert_eq!(resp.providers.len(), 1);
        assert_eq!(resp.providers[0].status, ProviderUsageStatus::Available);
        assert_eq!(resp.providers[0].plan.as_deref(), Some("pro"));
        assert_eq!(resp.providers[0].windows.len(), 1);
    }

    #[tokio::test]
    async fn get_account_usage_returns_error_on_failure() {
        let mut map = HashMap::new();
        map.insert(
            "bad".to_string(),
            Arc::new(StubAccountUsage {
                result: Some(Err("timeout".to_string())),
            }) as Arc<dyn AccountUsagePort>,
        );
        let uc = GetAccountUsage::new(Arc::new(map), empty_stub_read());
        let resp = uc.execute().await;
        assert_eq!(resp.providers.len(), 1);
        assert_eq!(resp.providers[0].status, ProviderUsageStatus::Error);
    }

    #[tokio::test]
    async fn get_account_usage_sorts_providers_by_name() {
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
        let resp = uc.execute().await;
        assert_eq!(resp.providers[0].provider, "anthropic");
        assert_eq!(resp.providers[1].provider, "zai");
    }

    #[tokio::test]
    async fn get_account_usage_empty_map_returns_empty() {
        let uc = GetAccountUsage::new(Arc::new(HashMap::new()), empty_stub_read());
        let resp = uc.execute().await;
        assert!(resp.providers.is_empty());
    }

    mod patch_config {
        use super::*;
        use crate::config::RoutingStrategy;
        use hub_api::{RouterSettingsPayload, RoutingStrategyPayload};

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

        #[async_trait::async_trait]
        impl ConfigRepository for CountingRepo {
            async fn load(&self) -> Result<Config, crate::config::ConfigError> {
                Err(crate::config::ConfigError::Validation("unused".into()))
            }

            async fn save(&self, config: &Config) -> Result<(), crate::config::ConfigError> {
                self.saves.lock().unwrap().push(config.clone());
                Ok(())
            }
        }

        fn patch_credential(name: &str, auth: AuthConfig) -> CredentialConfig {
            CredentialConfig {
                name: name.into(),
                mode: ProviderMode::Enabled,
                kind: ProviderKind::Anthropic,
                auth,
                anthropic_base_url: Some("https://example.invalid".into()),
                openai_base_url: None,
                format_mode: crate::config::FormatMode::Both,
                thinking_mode: crate::config::ThinkingMode::SplitOnly,
                max_concurrent: None,
                sanitize_empty_tools: false,
            }
        }

        /// Credentials `a` (OAuth, named by model `*`) and `b` (API key, unused).
        fn patch_fixture() -> (Arc<RwLock<Config>>, Arc<CountingRepo>, PatchConfig) {
            let cfg = Config {
                port: 8787,
                proxy_db: PathBuf::from("/tmp/proxy.db"),
                pricing_db: PathBuf::from("/tmp/pricing.db"),
                credentials: vec![
                    patch_credential(
                        "a",
                        AuthConfig::AnthropicOAuth {
                            access_token: "A".into(),
                            refresh_token: "R".into(),
                            expires_at_ms: 1,
                        },
                    ),
                    patch_credential("b", AuthConfig::ApiKey { value: "kb".into() }),
                ],
                models: vec![ModelEntry {
                    name: "*".into(),
                    strategy: Default::default(),
                    targets: vec![target("a")],
                }],
                affinity: Default::default(),
                quota: vec![],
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

        fn conflict(err: ProxyError) -> String {
            match err {
                ProxyError::Conflict(m) => m,
                other => panic!("expected Conflict, got {other:?}"),
            }
        }

        fn update(name: &str, credential: CredentialPayload, keep: bool) -> ConfigPatch {
            ConfigPatch::UpdateCredential {
                name: name.into(),
                req: CredentialUpdateRequest {
                    credential,
                    keep_stored_auth: keep,
                },
            }
        }

        /// A repo whose `save` yields for a while, so two unserialized
        /// writers would both read the old config before either commits.
        struct SlowRepo {
            last: std::sync::Mutex<Option<Config>>,
        }

        #[async_trait::async_trait]
        impl ConfigRepository for SlowRepo {
            async fn load(&self) -> Result<Config, crate::config::ConfigError> {
                Err(crate::config::ConfigError::Validation("unused".into()))
            }

            async fn save(&self, config: &Config) -> Result<(), crate::config::ConfigError> {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                *self.last.lock().unwrap() = Some(config.clone());
                Ok(())
            }
        }

        #[tokio::test]
        async fn config_writes_are_serialized() {
            let (config, _repo, _uc) = patch_fixture();
            let repo = Arc::new(SlowRepo {
                last: std::sync::Mutex::new(None),
            });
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
            let uc = Arc::new(PatchConfig::new(config.clone(), repo.clone(), live, http));

            let settings = |port: u16, retries: u32| {
                ConfigPatch::Settings(SettingsPayload {
                    port,
                    proxy_db: None,
                    pricing_db: None,
                    affinity: None,
                    router: Some(RouterSettingsPayload {
                        num_retries: retries,
                        request_timeout_secs: None,
                    }),
                })
            };
            let quota_patch = ConfigPatch::Quota(QuotaSectionPayload {
                quota: vec![hub_api::QuotaPayload {
                    provider: "a".into(),
                    window: "1h".into(),
                    max_requests: Some(5),
                    max_input_tokens: None,
                    max_output_tokens: None,
                    warn_pct: 80,
                }],
            });

            let (a, b) = tokio::join!(
                {
                    let uc = uc.clone();
                    async move { uc.execute(settings(8787, 3)).await }
                },
                {
                    let uc = uc.clone();
                    async move { uc.execute(quota_patch).await }
                }
            );
            a.unwrap();
            b.unwrap();

            let saved = repo.last.lock().unwrap().clone().expect("saved");
            assert_eq!(saved.router.num_retries, 3, "settings edit lost");
            assert_eq!(saved.quota.len(), 1, "quota edit lost");
        }

        #[tokio::test]
        async fn update_credential_keeps_tokens_refreshed_after_client_read() {
            let (config, repo, uc) = patch_fixture();
            let stale = snapshot(&config);
            config.write().unwrap().credentials[0].auth = AuthConfig::AnthropicOAuth {
                access_token: "B".into(),
                refresh_token: "R2".into(),
                expires_at_ms: 2,
            };
            let mut credential = stale.credentials[0].clone();
            credential.max_concurrent = Some(3);

            uc.execute(update("a", credential, true)).await.unwrap();

            let cfg = config.read().unwrap();
            match &cfg.credentials[0].auth {
                AuthConfig::AnthropicOAuth { access_token, .. } => assert_eq!(access_token, "B"),
                other => panic!("unexpected auth {other:?}"),
            }
            assert_eq!(cfg.credentials[0].max_concurrent, Some(3));
            assert_eq!(repo.save_count(), 1);
        }

        #[tokio::test]
        async fn update_credential_replaces_auth_when_not_keeping() {
            let (config, _repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[0].clone();
            credential.auth = AuthPayload::ApiKey {
                value: "new".into(),
            };
            uc.execute(update("a", credential, false)).await.unwrap();
            match &config.read().unwrap().credentials[0].auth {
                AuthConfig::ApiKey { value } => assert_eq!(value, "new"),
                other => panic!("unexpected auth {other:?}"),
            }
        }

        #[tokio::test]
        async fn update_credential_with_new_auth_type_replaces_even_when_keeping() {
            let (config, _repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[0].clone();
            credential.auth = AuthPayload::ApiKey {
                value: "switched".into(),
            };
            uc.execute(update("a", credential, true)).await.unwrap();
            match &config.read().unwrap().credentials[0].auth {
                AuthConfig::ApiKey { value } => assert_eq!(value, "switched"),
                other => panic!("unexpected auth {other:?}"),
            }
        }

        #[tokio::test]
        async fn update_credential_with_new_kind_replaces_even_when_keeping() {
            let (config, _repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[1].clone();
            credential.kind = "zai".into();
            credential.auth = AuthPayload::ApiKey {
                value: "zai-key".into(),
            };
            uc.execute(update("b", credential, true)).await.unwrap();
            match &config.read().unwrap().credentials[1].auth {
                AuthConfig::ApiKey { value } => assert_eq!(value, "zai-key"),
                other => panic!("unexpected auth {other:?}"),
            }
        }

        #[tokio::test]
        async fn create_credential_rejects_duplicate_name() {
            let (config, repo, uc) = patch_fixture();
            let dup = snapshot(&config).credentials[1].clone();
            let err = uc
                .execute(ConfigPatch::CreateCredential(dup))
                .await
                .unwrap_err();
            assert!(conflict(err).contains("already exists"));
            assert_eq!(repo.save_count(), 0);
        }

        #[tokio::test]
        async fn create_credential_appends() {
            let (config, repo, uc) = patch_fixture();
            let mut fresh = snapshot(&config).credentials[1].clone();
            fresh.name = "c".into();
            let out = uc
                .execute(ConfigPatch::CreateCredential(fresh))
                .await
                .unwrap();
            assert_eq!(out.credentials.len(), 3);
            assert_eq!(config.read().unwrap().credentials[2].name, "c");
            assert_eq!(repo.save_count(), 1);
        }

        #[tokio::test]
        async fn renaming_a_referenced_credential_is_a_conflict() {
            let (config, repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[0].clone();
            credential.name = "renamed".into();
            let msg = conflict(uc.execute(update("a", credential, true)).await.unwrap_err());
            assert!(msg.contains("model '*'"), "{msg}");
            assert_eq!(config.read().unwrap().credentials[0].name, "a");
            assert_eq!(repo.save_count(), 0);
        }

        #[tokio::test]
        async fn renaming_onto_an_existing_name_is_rejected() {
            let (config, _repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[1].clone();
            credential.name = "a".into();
            let err = uc.execute(update("b", credential, true)).await.unwrap_err();
            assert!(conflict(err).contains("already exists"));
        }

        #[tokio::test]
        async fn renaming_an_unreferenced_credential_succeeds() {
            let (config, _repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[1].clone();
            credential.name = "b2".into();
            uc.execute(update("b", credential, true)).await.unwrap();
            assert_eq!(config.read().unwrap().credentials[1].name, "b2");
        }

        #[tokio::test]
        async fn update_unknown_credential_is_rejected() {
            let (config, _repo, uc) = patch_fixture();
            let mut credential = snapshot(&config).credentials[0].clone();
            credential.name = "zzz".into();
            let err = uc
                .execute(update("zzz", credential, false))
                .await
                .unwrap_err();
            assert!(bad_request(err).contains("not found"));
        }

        #[tokio::test]
        async fn delete_credential_named_by_a_model_is_a_conflict() {
            let (config, repo, uc) = patch_fixture();
            let msg = conflict(
                uc.execute(ConfigPatch::DeleteCredential("a".into()))
                    .await
                    .unwrap_err(),
            );
            assert_eq!(msg, "cannot delete credential 'a': referenced by model '*'");
            assert_eq!(config.read().unwrap().credentials.len(), 2);
            assert_eq!(repo.save_count(), 0);
        }

        #[tokio::test]
        async fn delete_credential_named_by_quota_is_a_conflict() {
            let (config, repo, uc) = patch_fixture();
            config.write().unwrap().quota = vec![crate::config::QuotaRule {
                provider: "b".into(),
                window: "daily".into(),
                max_requests: Some(10),
                max_input_tokens: None,
                max_output_tokens: None,
                warn_pct: 80,
            }];
            let msg = conflict(
                uc.execute(ConfigPatch::DeleteCredential("b".into()))
                    .await
                    .unwrap_err(),
            );
            assert_eq!(
                msg,
                "cannot delete credential 'b': referenced by quota rule 0"
            );
            assert_eq!(config.read().unwrap().credentials.len(), 2);
            assert_eq!(repo.save_count(), 0);
        }

        #[tokio::test]
        async fn delete_unreferenced_credential_succeeds() {
            let (config, repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::DeleteCredential("b".into()))
                .await
                .unwrap();
            let cfg = config.read().unwrap();
            assert_eq!(cfg.credentials.len(), 1);
            assert_eq!(cfg.credentials[0].name, "a");
            assert_eq!(repo.save_count(), 1);
        }

        #[tokio::test]
        async fn settings_patch_overrides_db_paths() {
            let (config, _repo, uc) = patch_fixture();
            let out = uc
                .execute(ConfigPatch::Settings(SettingsPayload {
                    port: 8787,
                    proxy_db: Some("/tmp/other-proxy.db".into()),
                    pricing_db: Some("/tmp/other-pricing.db".into()),
                    affinity: None,
                    router: None,
                }))
                .await
                .unwrap();
            assert_eq!(out.proxy_db.as_deref(), Some("/tmp/other-proxy.db"));
            let cfg = config.read().unwrap();
            assert_eq!(cfg.pricing_db, PathBuf::from("/tmp/other-pricing.db"));
        }

        #[tokio::test]
        async fn container_managed_settings_refuse_port_and_db_changes() {
            let (config, repo, uc) = patch_fixture();
            let uc = uc.container_managed(true);
            let settings = |port: u16, proxy_db: Option<&str>| {
                ConfigPatch::Settings(SettingsPayload {
                    port,
                    proxy_db: proxy_db.map(Into::into),
                    pricing_db: None,
                    affinity: Some(AffinityPayload {
                        enabled: false,
                        headers: vec![],
                    }),
                    router: None,
                })
            };
            for patch in [settings(9999, None), settings(8787, Some("/elsewhere.db"))] {
                let msg = bad_request(uc.execute(patch).await.unwrap_err());
                assert!(msg.contains("managed by the container"), "got: {msg}");
            }
            assert_eq!(repo.save_count(), 0);

            // Unchanged values (what the locked web form sends) still save.
            uc.execute(settings(8787, Some("/tmp/proxy.db")))
                .await
                .unwrap();
            assert!(!config.read().unwrap().affinity.enabled);
            assert_eq!(repo.save_count(), 1);
        }

        #[tokio::test]
        async fn settings_patch_sets_router_and_affinity_and_keeps_them_when_absent() {
            let (config, _repo, uc) = patch_fixture();
            uc.execute(ConfigPatch::Settings(SettingsPayload {
                port: 8787,
                proxy_db: None,
                pricing_db: None,
                affinity: Some(AffinityPayload {
                    enabled: false,
                    headers: vec!["x-session-id".into()],
                }),
                router: Some(RouterSettingsPayload {
                    num_retries: 2,
                    request_timeout_secs: Some(30),
                }),
            }))
            .await
            .unwrap();
            let after = snapshot(&config);
            assert_eq!(after.router.num_retries, 2);
            assert!(!after.affinity.enabled);

            uc.execute(ConfigPatch::Settings(SettingsPayload {
                port: 8787,
                proxy_db: None,
                pricing_db: None,
                affinity: None,
                router: None,
            }))
            .await
            .unwrap();
            let again = snapshot(&config);
            assert_eq!(again.router.num_retries, 2, "absent keeps current");
            assert!(!again.affinity.enabled, "absent keeps current");
            assert_eq!(again.credentials, after.credentials);
            assert_eq!(again.models, after.models);
        }

        #[tokio::test]
        async fn settings_patch_rejects_out_of_range_router_settings() {
            let (_config, repo, uc) = patch_fixture();
            let err = uc
                .execute(ConfigPatch::Settings(SettingsPayload {
                    port: 8787,
                    proxy_db: None,
                    pricing_db: None,
                    affinity: None,
                    router: Some(RouterSettingsPayload {
                        num_retries: 9,
                        request_timeout_secs: None,
                    }),
                }))
                .await
                .unwrap_err();
            assert!(bad_request(err).contains("num_retries"));
            assert_eq!(repo.save_count(), 0);
        }

        fn smart(credential: &str) -> ModelEntryPayload {
            ModelEntryPayload {
                name: "smart".into(),
                strategy: RoutingStrategyPayload::RoundRobin,
                targets: vec![ModelTargetPayload {
                    credential: credential.into(),
                    model: "claude-sonnet-4".into(),
                    thinking_level: Some("unset".into()),
                    thinking_force: false,
                    format: None,
                }],
            }
        }

        #[tokio::test]
        async fn models_patch_replaces_the_whole_list() {
            let (config, repo, uc) = patch_fixture();
            let out = uc
                .execute(ConfigPatch::Models(ModelsSectionPayload {
                    models: vec![smart("b")],
                }))
                .await
                .unwrap();
            assert_eq!(out.models, vec![smart("b")]);
            let cfg = config.read().unwrap();
            assert_eq!(cfg.models.len(), 1);
            assert_eq!(cfg.models[0].strategy, RoutingStrategy::RoundRobin);
            assert_eq!(cfg.models[0].targets[0].credential, "b");
            assert_eq!(repo.save_count(), 1);
        }

        #[tokio::test]
        async fn models_patch_with_unknown_credential_is_rejected() {
            let (config, repo, uc) = patch_fixture();
            let err = uc
                .execute(ConfigPatch::Models(ModelsSectionPayload {
                    models: vec![smart("ghost")],
                }))
                .await
                .unwrap_err();
            assert!(bad_request(err).contains("unknown credential 'ghost'"));
            assert_eq!(config.read().unwrap().models.len(), 1);
            assert_eq!(repo.save_count(), 0);
        }

        #[tokio::test]
        async fn quota_patch_replaces_quota_section() {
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
            .await
            .unwrap();
            let cfg = config.read().unwrap();
            assert_eq!(cfg.quota.len(), 1);
            assert_eq!(cfg.quota[0].max_requests, Some(10));
        }

        #[tokio::test]
        async fn update_config_still_replaces_whole_config() {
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
            uc.execute(payload).await.unwrap();
            assert_eq!(config.read().unwrap().port, 1234);
            assert_eq!(repo.save_count(), 1);
        }
    }
}
