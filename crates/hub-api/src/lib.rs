//! Wire types for the proxy admin API. Pure data + serde, zero logic — both
//! the proxy daemon (server side) and the upcoming `proxy-tui` (client side)
//! depend on this crate so the on-the-wire shape stays in sync.

use serde::{Deserialize, Serialize};

mod auth;
pub use auth::*;
use std::collections::BTreeMap;

/// `GET /admin/status`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StatusResponse {
    /// Epoch milliseconds when the daemon started.
    pub started_at_ms: i64,
    /// Seconds since `started_at_ms`.
    pub uptime_seconds: u64,
    /// Total rows in the `requests` table.
    pub total_requests: u64,
    /// Per-provider counts. Key is the provider name as written to the DB
    /// (currently `"router"`, `"anthropic"`, `"zai"` — Phase 1 limitation).
    pub requests_by_provider: BTreeMap<String, u64>,
    /// Per-status counts (`started`, `completed`, `errored`).
    pub requests_by_status: BTreeMap<String, u64>,
    /// Current affinity (sticky-auth) configuration.
    pub affinity: AffinityStatus,
    /// Count of requests that involved cross-format translation and completed.
    pub translations_completed: u64,
    /// Count of requests that involved cross-format translation and errored.
    pub translations_failed: u64,
    /// Per-direction translation counts (e.g. `"anthropic→openai"` → 3).
    pub translation_directions: BTreeMap<String, u64>,
    /// True when a container (Docker) manages this proxy process
    /// (`CLI_ROUTER_CONTAINER=1`).
    #[serde(default)]
    pub managed_by_container: bool,
}

/// Affinity (sticky-auth) status reported by `GET /admin/status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct AffinityStatus {
    pub enabled: bool,
    pub headers: Vec<String>,
}

/// Affinity config for conversation-affinity hashing (editable via `ConfigPayload`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
pub struct AffinityPayload {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_affinity_headers")]
    pub headers: Vec<String>,
}

impl Default for AffinityPayload {
    fn default() -> Self {
        Self {
            enabled: default_true(),
            headers: default_affinity_headers(),
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_affinity_headers() -> Vec<String> {
    vec![
        "x-session-id".into(),
        "x-request-id".into(),
        "x-api-key".into(),
    ]
}

/// A single quota rule (editable via `ConfigPayload`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, utoipa::ToSchema)]
pub struct QuotaPayload {
    pub provider: String,
    pub window: String,
    #[serde(default)]
    pub max_requests: Option<u64>,
    #[serde(default)]
    pub max_input_tokens: Option<u64>,
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    #[serde(default = "default_warn_pct")]
    pub warn_pct: u8,
}

fn default_warn_pct() -> u8 {
    80
}

/// `GET /admin/config` and `PUT /admin/config` body.
///
/// Mirrors `hub::config::Config` but lives outside the hub crate so the
/// TUI can deserialise it without depending on the daemon.
///
/// Auth secrets are NOT redacted — the admin API is bound to `127.0.0.1` and
/// presumed trusted. If you expose it beyond loopback, add a bearer token in
/// front (Phase 2 does not).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ConfigPayload {
    pub port: u16,
    /// Upstream accounts and keys, in list order.
    #[serde(default)]
    pub credentials: Vec<CredentialPayload>,
    /// Model names clients can request, in resolution order for wildcards.
    #[serde(default)]
    pub models: Vec<ModelEntryPayload>,
    #[serde(default)]
    pub quota: Vec<QuotaPayload>,
    #[serde(default)]
    pub affinity: AffinityPayload,
    /// Retries and per-attempt timeout for upstream calls.
    #[serde(default)]
    pub router: RouterSettingsPayload,
}

/// Body of a single-credential update. With `keep_stored_auth`, the server
/// keeps the auth it currently holds and ignores `credential.auth`, so a stale
/// client copy can't overwrite tokens refreshed in the background.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CredentialUpdateRequest {
    pub credential: CredentialPayload,
    #[serde(default)]
    pub keep_stored_auth: bool,
}

/// Retries for transient upstream failures and a per-attempt timeout.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RouterSettingsPayload {
    /// Extra attempts after a retryable failure (429, 5xx, 529, transport
    /// error, timeout), 0–5.
    #[serde(default)]
    pub num_retries: u32,
    /// Per-attempt upstream timeout in seconds (1–3600); `null` = no limit.
    #[serde(default)]
    pub request_timeout_secs: Option<u64>,
}

/// Quota section of the config.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct QuotaSectionPayload {
    pub quota: Vec<QuotaPayload>,
}

/// Daemon-level settings (`PUT /admin/settings`). A `None` affinity or router
/// keeps the current value.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SettingsPayload {
    pub port: u16,
    #[serde(default)]
    pub affinity: Option<AffinityPayload>,
    #[serde(default)]
    pub router: Option<RouterSettingsPayload>,
}

// ---- Credential kinds ----

/// `GET /admin/credential-kinds` — one entry per credential kind, in the
/// proxy's declaration order. Clients render the credential form from this
/// instead of keeping their own per-kind rules.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CredentialKindsResponse {
    pub kinds: Vec<CredentialKindInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CredentialKindInfo {
    /// Wire value for `CredentialPayload.kind`.
    pub kind: String,
    /// Human-readable name.
    pub label: String,
    pub default_anthropic_base_url: Option<String>,
    pub default_openai_base_url: Option<String>,
    /// `AuthPayload` `type` tags this kind accepts.
    pub auth_types: Vec<String>,
    /// `ModelTargetPayload.thinking_level` values a target on this kind may
    /// use, besides `unset` (always valid).
    pub thinking_levels: Vec<String>,
    pub supports_thinking_mode: bool,
    pub supports_format_mode: bool,
    pub supports_sanitize_empty_tools: bool,
    /// Model entries a client may offer when adding models for a credential
    /// of this kind. Seeds only; the stored model list is what routes.
    pub suggested_models: Vec<SuggestedModel>,
    /// Default model for the credential connectivity test.
    pub suggested_test_model: Option<String>,
    /// Interactive sign-in flow the admin API offers for this kind:
    /// `anthropic_oauth` (`/admin/oauth/anthropic/*`), `openai_oauth`
    /// (`/admin/oauth/openai/*`) or `muse_device` (`/admin/oauth/muse/*`).
    pub login_flow: Option<String>,
}

/// A model name (exact or wildcard) and the wire format its target forces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct SuggestedModel {
    pub name: String,
    /// `anthropic` | `openai` | `responses`.
    pub format: String,
}

/// One upstream account or key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CredentialPayload {
    pub name: String,
    pub kind: String,
    /// How far this credential participates: `enabled` | `monitor` |
    /// `disabled`. `monitor` keeps reporting account usage while never being
    /// routed to. Absent means the daemon falls back to `enabled` below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Two-state flag. The daemon writes it as `mode == enabled` and only
    /// reads it when `mode` is absent.
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub auth: AuthPayload,
    #[serde(default)]
    pub anthropic_base_url: Option<String>,
    #[serde(default)]
    pub openai_base_url: Option<String>,
    /// MiniMax: `split_only` (default) or `strip_all`.
    #[serde(default)]
    pub thinking_mode: Option<String>,
    /// Which configured endpoint(s) the proxy may use: `both` (default),
    /// `anthropic`, or `openai`. Pinning one format makes the proxy translate
    /// clients that speak the other.
    #[serde(default)]
    pub format_mode: Option<String>,
    /// Max in-flight requests through this credential, shared by every model
    /// target naming it.
    #[serde(default)]
    pub max_concurrent: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sanitize_empty_tools: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthPayload {
    ApiKey {
        value: String,
    },
    Bearer {
        value: String,
    },
    #[serde(rename = "anthropic_oauth")]
    AnthropicOAuth {
        access_token: String,
        refresh_token: String,
        expires_at_ms: u64,
    },
    #[serde(rename = "openai_oauth")]
    OpenAiOAuth {
        access_token: String,
        refresh_token: String,
        expires_at_ms: u64,
    },
}

impl AuthPayload {
    /// The same auth with every secret blanked, for readers who may not see it.
    pub fn redacted(&self) -> Self {
        match self {
            Self::ApiKey { .. } => Self::ApiKey {
                value: String::new(),
            },
            Self::Bearer { .. } => Self::Bearer {
                value: String::new(),
            },
            Self::AnthropicOAuth { expires_at_ms, .. } => Self::AnthropicOAuth {
                access_token: String::new(),
                refresh_token: String::new(),
                expires_at_ms: *expires_at_ms,
            },
            Self::OpenAiOAuth { expires_at_ms, .. } => Self::OpenAiOAuth {
                access_token: String::new(),
                refresh_token: String::new(),
                expires_at_ms: *expires_at_ms,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategyPayload {
    #[default]
    Failover,
    RoundRobin,
}

/// A model name clients can request (exact, or a glob such as `minimax-*`),
/// served from `targets` using `strategy` (failover in order, or round-robin).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct ModelEntryPayload {
    pub name: String,
    #[serde(default)]
    pub strategy: RoutingStrategyPayload,
    pub targets: Vec<ModelTargetPayload>,
}

/// One target of a model entry: the credential, the upstream model sent to
/// it, and how that model is driven.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
pub struct ModelTargetPayload {
    pub credential: String,
    /// Upstream model name. `*` passes the client's requested name through.
    pub model: String,
    /// One of the credential kind's `thinking_levels`, or `unset`. Absent or
    /// empty means `unset`.
    #[serde(default)]
    pub thinking_level: Option<String>,
    /// When true the level overrides a value the client sent; when false it
    /// only fills in what the client omitted.
    #[serde(default)]
    pub thinking_force: bool,
    /// Forces the wire format: `anthropic` | `openai` | `responses`. Absent
    /// lets the credential's URLs and `format_mode` decide.
    #[serde(default)]
    pub format: Option<String>,
}

/// The model list (`PUT /admin/models` replaces it whole).
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelsSectionPayload {
    pub models: Vec<ModelEntryPayload>,
}

/// `GET /admin/requests/recent?limit=N&offset=M`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RecentRequestsResponse {
    pub items: Vec<RecentRequestItem>,
    pub total_count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct RecentRequestItem {
    pub id: String,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub provider: String,
    pub model: String,
    pub status: String,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_read_tokens: Option<i64>,
    pub cache_creation_tokens: Option<i64>,
    pub cost_usd: Option<f64>,
    pub error_message: Option<String>,
    /// Cross-format translation direction, e.g. `"anthropic→openai"`.
    /// `None` when the request was a passthrough (no translation).
    #[serde(default)]
    pub translation_direction: Option<String>,
    /// The virtual key the request came with.
    #[serde(default)]
    pub api_key_id: Option<i64>,
    /// Model actually sent upstream when it differs from `model` (virtual model names,
    /// `credential/model` namespaces). `None` for rows recorded before it was
    /// tracked.
    #[serde(default)]
    pub upstream_model: Option<String>,
}

/// `POST /admin/credentials/:name/test` request body.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TestProviderRequest {
    /// Upstream model id to ping with (e.g. `"claude-3-5-haiku-latest"` for an
    /// Anthropic credential, `"glm-4.5-air"` for Z.ai).
    pub model: String,
}

/// `POST /admin/credentials/:name/test`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct TestProviderResponse {
    pub success: bool,
    pub status_code: Option<u16>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Wire body of every `ProxyError` response: `{"error":{"type":...,"message":...}}`.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ErrorEnvelope {
    pub error: ErrorDetail,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ErrorDetail {
    #[serde(rename = "type")]
    pub r#type: String,
    /// Absent for opaque failures (`internal`, `upstream_unavailable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Minimal error envelope returned on failure.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ApiError {
    pub error: String,
}

// ---- OAuth (Anthropic, paste flow) ----

/// `POST /admin/oauth/anthropic/start` request body — names the credential
/// whose auth will be replaced once the flow completes.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StartOAuthRequest {
    pub credential_name: String,
}

/// `POST /admin/oauth/anthropic/start` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct StartOAuthResponse {
    /// Open this in a browser. Anthropic redirects to a manual-callback
    /// page that displays `code#state` for the user to copy.
    pub authorization_url: String,
    /// Echoed in `CompleteOAuthRequest` so the daemon can match the
    /// pasted code back to the right PKCE verifier.
    pub state_id: String,
    /// Code the user types on the verification page. Set only by the
    /// device-code flow (Muse); paste flows leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_code: Option<String>,
}

/// `POST /admin/oauth/anthropic/complete` request body.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CompleteOAuthRequest {
    pub state_id: String,
    /// The `code` value from the redirect URL (everything before `#`).
    pub code: String,
    pub credential_name: String,
}

/// `POST /admin/oauth/anthropic/complete` response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CompleteOAuthResponse {
    pub success: bool,
    pub error: Option<String>,
    /// Updated config snapshot if `success` — the named credential now has
    /// `auth = bearer` with the access token from Anthropic.
    pub config: Option<ConfigPayload>,
    /// Device-code flow only: the user has not approved yet. The login is
    /// still open — call `complete` again after approving.
    #[serde(default)]
    pub pending: bool,
}

/// `POST /v1/usage/ingest` — usage rows a local collector read from
/// OpenCode, Claude Code or Codex. At most 1000 rows per request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestRequest {
    /// Names the machine the rows come from; part of each row's identity.
    pub machine_name: String,
    pub rows: Vec<IngestRow>,
}

/// One assistant message's usage. Identity: `(machine_name, source,
/// source_message_id)`; sending it again replaces the stored row.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestRow {
    /// `opencode`, `claude_code` or `codex`.
    pub source: String,
    pub source_message_id: String,
    pub session_id: String,
    pub project: String,
    pub model: String,
    pub provider: String,
    pub occurred_at_ms: i64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// Cost the source tool recorded, if any; used when the server has no
    /// price for the model.
    pub source_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct IngestResponse {
    /// Rows stored (after merging repeats of one identity).
    pub accepted: usize,
}

/// `GET /admin/collected-usage/summary?from_ms=<ms>&to_ms=<ms>` — collected
/// usage grouped three ways. Cost is the server price, else the source's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectedUsageSummaryResponse {
    pub from_ms: i64,
    pub to_ms: i64,
    /// Key `YYYY-MM-DD` (server time zone), ascending.
    pub daily: Vec<CollectedTotalItem>,
    /// Key model, by cost descending.
    pub models: Vec<CollectedTotalItem>,
    /// Key `machine/source`, by cost descending.
    pub machines: Vec<CollectedTotalItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CollectedTotalItem {
    pub key: String,
    pub messages: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub cost_usd: f64,
}

/// `GET /admin/usage/summary?from=<ms>&to=<ms>`
///
/// Server-side aggregated view of the proxy's request log. `from`/`to` are
/// inclusive epoch milliseconds. Both arrays are empty when no rows match.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UsageSummaryResponse {
    pub from_ms: i64,
    pub to_ms: i64,
    /// One row per local-tz day. Sorted by `date` ascending.
    pub daily: Vec<DailyUsageRow>,
    /// One row per (model, provider) pair. Sorted by `cost_usd` descending.
    pub models: Vec<ModelUsageRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct DailyUsageRow {
    /// Local-tz date as `YYYY-MM-DD`.
    pub date: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelUsageRow {
    pub model: String,
    /// Value from `requests.provider` as logged — may be `"anthropic"`,
    /// `"zai"`, or `"router"` per the existing `StatusResponse` note.
    pub provider: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub cost_usd: f64,
}

// ---- Quota status ----

/// `GET /admin/quota/status`
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct QuotaStatusListDto {
    pub quotas: Vec<QuotaStatusDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct QuotaStatusDto {
    pub provider: String,
    pub window: String,
    pub window_resets_in_ms: u64,
    pub requests: QuotaMetricDto,
    pub input_tokens: QuotaMetricDto,
    pub output_tokens: QuotaMetricDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct QuotaMetricDto {
    pub used: u64,
    pub max: Option<u64>,
    pub pct: u8,
    pub state: QuotaMetricState,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum QuotaMetricState {
    Ok,
    Warn,
    Rejecting,
    Unconfigured,
}

// ---------------------------------------------------------------------------
// Account usage DTOs
// ---------------------------------------------------------------------------

/// `GET /admin/account/usage`
///
/// Merged account-level usage from all configured providers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct AccountUsageResponse {
    pub providers: Vec<ProviderAccountUsageDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ProviderAccountUsageDto {
    pub provider: String,
    pub status: ProviderUsageStatus,
    pub plan: Option<String>,
    pub windows: Vec<UsageWindowDto>,
    pub model_usage: Option<ModelUsageDto>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub monthly_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProviderUsageStatus {
    Available,
    NotSupported,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UsageWindowDto {
    pub label: String,
    pub used_pct: f64,
    pub used: Option<u64>,
    pub limit: Option<u64>,
    pub resets_at_ms: Option<i64>,
    pub sub_items: Vec<UsageSubItemDto>,
    /// True when this window shows balance info (text) instead of a quota bar.
    #[serde(default)]
    pub is_balance_info: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct UsageSubItemDto {
    pub label: String,
    pub used: u64,
}

/// Per-model usage breakdown item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelBreakdownItemDto {
    pub model: String,
    pub tokens: u64,
    pub calls: u64,
    #[serde(default)]
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, utoipa::ToSchema)]
pub struct ModelUsageDto {
    pub total_tokens: u64,
    pub total_calls: u64,
    pub period_start_ms: i64,
    pub period_end_ms: i64,
    #[serde(default)]
    pub model_breakdown: Vec<ModelBreakdownItemDto>,
}

#[cfg(test)]
mod usage_summary_tests {
    use super::*;

    #[test]
    fn usage_summary_response_round_trips_through_json() {
        let original = UsageSummaryResponse {
            from_ms: 1_700_000_000_000,
            to_ms: 1_700_086_400_000,
            daily: vec![DailyUsageRow {
                date: "2026-05-03".into(),
                requests: 12,
                input_tokens: 1_000,
                output_tokens: 200,
                cache_read_tokens: 5_000,
                cache_creation_tokens: 0,
                cost_usd: 0.42,
            }],
            models: vec![ModelUsageRow {
                model: "claude-opus-4-5".into(),
                provider: "anthropic".into(),
                requests: 12,
                input_tokens: 1_000,
                output_tokens: 200,
                cache_read_tokens: 5_000,
                cache_creation_tokens: 0,
                cost_usd: 0.42,
            }],
        };

        let json = serde_json::to_string(&original).unwrap();
        let decoded: UsageSummaryResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, original);
    }
}

#[cfg(test)]
mod account_usage_tests {
    use super::*;

    #[test]
    fn account_usage_response_round_trips_through_json() {
        let original = AccountUsageResponse {
            providers: vec![
                ProviderAccountUsageDto {
                    provider: "zai".into(),
                    status: ProviderUsageStatus::Available,
                    plan: Some("pro".into()),
                    windows: vec![UsageWindowDto {
                        label: "5h Token".into(),
                        used_pct: 40.5,
                        used: Some(16_200_000),
                        limit: Some(40_000_000),
                        resets_at_ms: Some(1_746_300_000_000),
                        sub_items: vec![],
                        is_balance_info: false,
                    }],
                    model_usage: Some(ModelUsageDto {
                        total_tokens: 12_500_000,
                        total_calls: 1_234,
                        period_start_ms: 1_746_220_800_000,
                        period_end_ms: 1_746_292_800_000,
                        model_breakdown: vec![],
                    }),
                    error_message: None,
                    monthly_cost_usd: None,
                },
                ProviderAccountUsageDto {
                    provider: "anthropic".into(),
                    status: ProviderUsageStatus::NotSupported,
                    plan: None,
                    windows: vec![],
                    model_usage: None,
                    error_message: None,
                    monthly_cost_usd: None,
                },
            ],
        };

        let json = serde_json::to_string(&original).unwrap();
        let decoded: AccountUsageResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn provider_usage_status_serializes_as_snake_case() {
        let s = serde_json::to_string(&ProviderUsageStatus::NotSupported).unwrap();
        assert_eq!(s, "\"not_supported\"");
    }

    #[test]
    fn model_breakdown_dto_round_trips_through_json() {
        let original = ModelUsageDto {
            total_tokens: 1_200_000,
            total_calls: 500,
            period_start_ms: 1_746_220_800_000,
            period_end_ms: 1_746_292_800_000,
            model_breakdown: vec![
                ModelBreakdownItemDto {
                    model: "deepseek-chat".into(),
                    tokens: 800_000,
                    calls: 300,
                    cost_usd: 1.20,
                },
                ModelBreakdownItemDto {
                    model: "deepseek-reasoner".into(),
                    tokens: 400_000,
                    calls: 200,
                    cost_usd: 0.80,
                },
            ],
        };
        let json = serde_json::to_string(&original).unwrap();
        let decoded: ModelUsageDto = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, original);
        assert_eq!(decoded.model_breakdown.len(), 2);
    }

    #[test]
    fn model_usage_dto_defaults_empty_breakdown() {
        let json = r#"{"total_tokens":100,"total_calls":1,"period_start_ms":0,"period_end_ms":0}"#;
        let decoded: ModelUsageDto = serde_json::from_str(json).unwrap();
        assert!(decoded.model_breakdown.is_empty());
    }
}

#[cfg(test)]
mod config_payload_tests {
    use super::*;

    #[test]
    fn auth_payload_rejects_passthrough() {
        assert!(serde_json::from_str::<AuthPayload>(r#"{"type":"passthrough"}"#).is_err());
        assert!(serde_json::from_str::<AuthPayload>(r#"{"type":"codex_auto"}"#).is_err());
    }

    #[test]
    fn openai_oauth_payload_round_trips() {
        let auth = AuthPayload::OpenAiOAuth {
            access_token: "at".into(),
            refresh_token: "rt".into(),
            expires_at_ms: 999,
        };
        let json = serde_json::to_string(&auth).unwrap();
        assert!(json.contains("\"type\":\"openai_oauth\""));
        let back: AuthPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(auth, back);
    }

    #[test]
    fn config_payload_round_trips_through_json() {
        let payload = ConfigPayload {
            port: 8787,
            credentials: vec![CredentialPayload {
                name: "anthropic".into(),
                kind: "anthropic".into(),
                mode: None,
                enabled: true,
                auth: AuthPayload::ApiKey {
                    value: "sk-test".into(),
                },
                anthropic_base_url: None,
                openai_base_url: None,
                thinking_mode: None,
                format_mode: None,
                max_concurrent: None,
                sanitize_empty_tools: None,
            }],
            models: vec![ModelEntryPayload {
                name: "smart".into(),
                strategy: RoutingStrategyPayload::RoundRobin,
                targets: vec![ModelTargetPayload {
                    credential: "anthropic".into(),
                    model: "claude-sonnet-4".into(),
                    thinking_level: Some("high".into()),
                    thinking_force: true,
                    format: Some("anthropic".into()),
                }],
            }],
            quota: vec![QuotaPayload {
                provider: "zai".into(),
                window: "rolling:1h".into(),
                max_requests: Some(100),
                max_input_tokens: None,
                max_output_tokens: None,
                warn_pct: 80,
            }],
            affinity: AffinityPayload {
                enabled: true,
                headers: vec!["x-session-id".into()],
            },
            router: RouterSettingsPayload {
                num_retries: 2,
                request_timeout_secs: Some(30),
            },
        };
        let json_str = serde_json::to_string(&payload).unwrap();
        let parsed: ConfigPayload = serde_json::from_str(&json_str).unwrap();
        assert_eq!(parsed.port, 8787);
        assert_eq!(parsed.credentials, payload.credentials);
        assert_eq!(parsed.models, payload.models);
        assert_eq!(parsed.router, payload.router);
        assert_eq!(parsed.quota.len(), 1);
        assert_eq!(parsed.quota[0].provider, "zai");
        assert!(parsed.affinity.enabled);
    }

    #[test]
    fn config_payload_defaults_when_empty_json() {
        let json_str = r#"{"port":8787}"#;
        let parsed: ConfigPayload = serde_json::from_str(json_str).unwrap();
        assert!(parsed.credentials.is_empty());
        assert!(parsed.models.is_empty());
        assert!(parsed.quota.is_empty());
        assert!(parsed.affinity.enabled);
        assert_eq!(parsed.router, RouterSettingsPayload::default());
    }

    #[test]
    fn model_target_payload_defaults_optional_fields() {
        let json = r#"{"credential":"zai","model":"*"}"#;
        let target: ModelTargetPayload = serde_json::from_str(json).unwrap();
        assert_eq!(target.thinking_level, None);
        assert!(!target.thinking_force);
        assert_eq!(target.format, None);
    }

    #[test]
    fn credential_payload_defaults_enabled_to_true() {
        let json =
            r#"{"name":"anthropic","kind":"anthropic","auth":{"type":"api_key","value":"k"}}"#;
        let payload: CredentialPayload = serde_json::from_str(json).unwrap();
        assert!(payload.enabled);
    }

    #[test]
    fn credential_payload_carries_mode() {
        let json =
            r#"{"name":"zai","kind":"zai","mode":"monitor","auth":{"type":"api_key","value":"k"}}"#;
        let payload: CredentialPayload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.mode.as_deref(), Some("monitor"));
    }

    #[test]
    fn oauth_requests_name_the_credential() {
        let json = serde_json::to_value(StartOAuthRequest {
            credential_name: "claude".into(),
        })
        .unwrap();
        assert_eq!(json, serde_json::json!({"credential_name": "claude"}));
    }
}
