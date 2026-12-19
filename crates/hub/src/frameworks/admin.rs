//! Admin control-plane HTTP handlers under `/admin/*`. Wraps the admin use
//! cases with axum extractors and returns JSON shaped per `hub_api`.
//!
//! Bound to `127.0.0.1` only by `serve()` — there is no auth on these
//! endpoints. Don't expose the proxy beyond loopback without putting a
//! bearer-token middleware in front.

use crate::application::errors::ProxyError;
use crate::application::use_cases::admin::ConfigPatch;
use crate::application::use_cases::{
    CompleteAnthropicOAuth, CompleteMuseLogin, CompleteOpenAiOAuth, GetAccountUsage, GetConfig,
    GetCredentialKinds, GetQuotaStatus, GetRecentRequests, GetStatus, GetUsageSummary, PatchConfig,
    StartAnthropicOAuth, StartMuseLogin, StartOpenAiOAuth, TestCredential, UpdateConfig,
};
use crate::domain::RequestScope;
use axum::extract::{FromRef, Path, Query, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use hub_api::{
    AccountUsageResponse, ApiError, CompleteOAuthRequest, CompleteOAuthResponse, ConfigPayload,
    CredentialKindsResponse, CredentialPayload, CredentialUpdateRequest, ErrorEnvelope,
    ModelsSectionPayload, QuotaSectionPayload, QuotaStatusListDto, RecentRequestsResponse,
    SettingsPayload, StartOAuthRequest, StartOAuthResponse, StatusResponse, TestProviderRequest,
    TestProviderResponse, UsageSummaryResponse,
};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Clone)]
pub struct AdminState {
    pub get_status: Arc<GetStatus>,
    pub get_config: Arc<GetConfig>,
    pub get_recent: Arc<GetRecentRequests>,
    pub update_config: Arc<UpdateConfig>,
    pub patch_config: Arc<PatchConfig>,
    pub get_credential_kinds: Arc<GetCredentialKinds>,
    pub test_credential: Arc<TestCredential>,
    pub start_oauth: Arc<StartAnthropicOAuth>,
    pub complete_oauth: Arc<CompleteAnthropicOAuth>,
    pub start_openai_oauth: Arc<StartOpenAiOAuth>,
    pub complete_openai_oauth: Arc<CompleteOpenAiOAuth>,
    pub start_muse_login: Arc<StartMuseLogin>,
    pub complete_muse_login: Arc<CompleteMuseLogin>,
    pub usage_summary: Arc<GetUsageSummary>,
    /// Usage pushed by local collectors (`/v1/usage/ingest`).
    pub collected_usage: Arc<crate::application::use_cases::CollectedUsage>,
    pub quota_status: Arc<GetQuotaStatus>,
    pub account_usage: Arc<GetAccountUsage>,
    /// Prometheus metrics served at `/metrics`.
    pub metrics: Arc<crate::adapters::metrics::Metrics>,
    /// Resolves keys and sessions to a caller.
    pub authenticator: Arc<dyn crate::application::auth::Authenticator>,
    /// Login, sessions, keys, users and roles.
    pub access: Arc<crate::frameworks::access::Access>,
}

impl FromRef<AdminState> for Arc<GetUsageSummary> {
    fn from_ref(s: &AdminState) -> Self {
        s.usage_summary.clone()
    }
}

impl FromRef<AdminState> for Arc<GetAccountUsage> {
    fn from_ref(s: &AdminState) -> Self {
        s.account_usage.clone()
    }
}

pub fn build_admin_router(state: AdminState) -> Router {
    use crate::frameworks::auth::{require_session, with_permissions};
    let usage = with_permissions(
        Router::new()
            .route("/admin/status", get(status_handler))
            .route("/metrics", get(metrics_handler))
            .route("/admin/requests/recent", get(recent_handler))
            .route("/admin/usage/summary", get(usage_summary_handler)),
        &["usage.read"],
    );
    let usage_all = with_permissions(
        Router::new()
            .route("/admin/account/usage", get(account_usage_handler))
            .route("/admin/quota/status", get(quota_status_handler)),
        &["usage.read_all"],
    );
    let credentials_read = with_permissions(
        Router::new()
            .route("/admin/config", get(get_config_handler))
            .route("/admin/credential-kinds", get(credential_kinds_handler)),
        &["credentials.read"],
    );
    let credentials_write = with_permissions(
        Router::new()
            .route("/admin/credentials", post(create_credential_handler))
            .route(
                "/admin/credentials/:name",
                put(update_credential_handler).delete(delete_credential_handler),
            )
            .route(
                "/admin/credentials/:name/test",
                post(test_credential_handler),
            )
            .route("/admin/oauth/anthropic/start", post(oauth_start_handler))
            .route(
                "/admin/oauth/anthropic/complete",
                post(oauth_complete_handler),
            )
            .route(
                "/admin/oauth/openai/start",
                post(openai_oauth_start_handler),
            )
            .route(
                "/admin/oauth/openai/complete",
                post(openai_oauth_complete_handler),
            )
            .route("/admin/oauth/muse/start", post(muse_login_start_handler))
            .route(
                "/admin/oauth/muse/complete",
                post(muse_login_complete_handler),
            ),
        &["credentials.write"],
    );
    let models_write = with_permissions(
        Router::new().route("/admin/models", put(update_models_handler)),
        &["models.write"],
    );
    let settings_write = with_permissions(
        Router::new()
            .route("/admin/settings", put(update_settings_handler))
            .route("/admin/quota", put(update_quota_handler)),
        &["settings.write"],
    );
    let whole_config = with_permissions(
        Router::new().route("/admin/config", put(update_config_handler)),
        &["credentials.write", "models.write", "settings.write"],
    );
    let access = crate::frameworks::access::build_access_router(
        state.access.clone(),
        state.authenticator.clone(),
    );
    let authenticator = state.authenticator.clone();
    usage
        .merge(usage_all)
        .merge(credentials_read)
        .merge(credentials_write)
        .merge(models_write)
        .merge(settings_write)
        .merge(whole_config)
        .with_state(state)
        .route_layer(axum::middleware::from_fn_with_state(
            authenticator,
            require_session,
        ))
        .merge(access)
}

#[utoipa::path(
    get,
    path = "/admin/status",
    responses(
        (status = 200, description = "Proxy uptime and request counts", body = StatusResponse),
        (status = 500, description = "Internal error"),
    ),
    tag = "Admin"
)]
async fn status_handler(State(s): State<AdminState>) -> Result<Json<StatusResponse>, ProxyError> {
    Ok(Json(s.get_status.execute().await?))
}

#[utoipa::path(
    get,
    path = "/admin/credential-kinds",
    responses(
        (status = 200, description = "Per-kind metadata for building credential forms", body = CredentialKindsResponse),
    ),
    tag = "Admin"
)]
async fn credential_kinds_handler(State(s): State<AdminState>) -> Json<CredentialKindsResponse> {
    Json(s.get_credential_kinds.execute())
}

#[utoipa::path(
    get,
    path = "/admin/config",
    responses(
        (status = 200, description = "Current proxy configuration", body = ConfigPayload),
        (status = 500, description = "Internal error"),
    ),
    tag = "Admin"
)]
async fn get_config_handler(
    State(s): State<AdminState>,
    axum::Extension(caller): axum::Extension<crate::application::auth::Principal>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    let mut config = s.get_config.execute()?;
    // Upstream secrets go only to callers who may change them.
    if !caller.permissions.has("credentials.write") {
        for c in &mut config.credentials {
            c.auth = c.auth.redacted();
        }
    }
    Ok(Json(config))
}

#[utoipa::path(
    put,
    path = "/admin/config",
    request_body = ConfigPayload,
    responses(
        (status = 200, description = "Config updated, returns new config", body = ConfigPayload),
        (status = 400, description = "Invalid config payload"),
        (status = 500, description = "Internal error"),
    ),
    tag = "Admin"
)]
async fn update_config_handler(
    State(s): State<AdminState>,
    Json(payload): Json<ConfigPayload>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    s.update_config.execute(payload).await?;
    Ok(Json(s.get_config.execute()?))
}

#[utoipa::path(
    post,
    path = "/admin/credentials",
    request_body = CredentialPayload,
    responses(
        (status = 200, description = "Credential created, returns new config", body = ConfigPayload),
        (status = 400, description = "Rejected change", body = ErrorEnvelope),
        (status = 409, description = "A credential with this name already exists", body = ErrorEnvelope),
    ),
    tag = "Credentials"
)]
async fn create_credential_handler(
    State(s): State<AdminState>,
    Json(req): Json<CredentialPayload>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    Ok(Json(
        s.patch_config
            .execute(ConfigPatch::CreateCredential(req))
            .await?,
    ))
}

#[utoipa::path(
    put,
    path = "/admin/credentials/{name}",
    params(("name" = String, Path, description = "Credential name")),
    request_body = CredentialUpdateRequest,
    responses(
        (status = 200, description = "Credential updated, returns new config", body = ConfigPayload),
        (status = 400, description = "Rejected change", body = ErrorEnvelope),
        (status = 409, description = "Rename onto an existing name, or of a credential that model targets or quota rules name", body = ErrorEnvelope),
    ),
    tag = "Credentials"
)]
async fn update_credential_handler(
    State(s): State<AdminState>,
    Path(name): Path<String>,
    Json(req): Json<CredentialUpdateRequest>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    Ok(Json(
        s.patch_config
            .execute(ConfigPatch::UpdateCredential { name, req })
            .await?,
    ))
}

#[utoipa::path(
    delete,
    path = "/admin/credentials/{name}",
    params(("name" = String, Path, description = "Credential name")),
    responses(
        (status = 200, description = "Credential deleted, returns new config", body = ConfigPayload),
        (status = 400, description = "Rejected change", body = ErrorEnvelope),
        (status = 409, description = "Credential still named by model targets or quota rules", body = ErrorEnvelope),
    ),
    tag = "Credentials"
)]
async fn delete_credential_handler(
    State(s): State<AdminState>,
    Path(name): Path<String>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    Ok(Json(
        s.patch_config
            .execute(ConfigPatch::DeleteCredential(name))
            .await?,
    ))
}

#[utoipa::path(
    put,
    path = "/admin/quota",
    request_body = QuotaSectionPayload,
    responses(
        (status = 200, description = "Quota updated, returns new config", body = ConfigPayload),
        (status = 400, description = "Rejected change", body = ErrorEnvelope),
    ),
    tag = "Admin"
)]
async fn update_quota_handler(
    State(s): State<AdminState>,
    Json(req): Json<QuotaSectionPayload>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    Ok(Json(s.patch_config.execute(ConfigPatch::Quota(req)).await?))
}

#[utoipa::path(
    get,
    path = "/metrics",
    responses(
        (status = 200, description = "Prometheus text exposition (version 0.0.4)", content_type = "text/plain"),
        (status = 403, description = "Non-loopback Host header"),
    ),
    tag = "Usage"
)]
async fn metrics_handler(State(s): State<AdminState>) -> axum::response::Response {
    use axum::response::IntoResponse;
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        s.metrics.render(),
    )
        .into_response()
}

#[utoipa::path(
    put,
    path = "/admin/models",
    request_body = ModelsSectionPayload,
    responses(
        (status = 200, description = "Model list replaced, returns new config", body = ConfigPayload),
        (status = 400, description = "Rejected change", body = ErrorEnvelope),
    ),
    tag = "Admin"
)]
async fn update_models_handler(
    State(s): State<AdminState>,
    Json(req): Json<ModelsSectionPayload>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    Ok(Json(
        s.patch_config.execute(ConfigPatch::Models(req)).await?,
    ))
}

#[utoipa::path(
    put,
    path = "/admin/settings",
    request_body = SettingsPayload,
    responses(
        (status = 200, description = "Settings updated, returns new config", body = ConfigPayload),
        (status = 400, description = "Rejected change", body = ErrorEnvelope),
    ),
    tag = "Admin"
)]
async fn update_settings_handler(
    State(s): State<AdminState>,
    Json(req): Json<SettingsPayload>,
) -> Result<Json<ConfigPayload>, ProxyError> {
    Ok(Json(
        s.patch_config.execute(ConfigPatch::Settings(req)).await?,
    ))
}

#[derive(Deserialize)]
struct RecentParams {
    limit: Option<u32>,
    offset: Option<u32>,
    key: Option<i64>,
}

/// The rows a caller may read: their own unless they hold `usage.read_all`,
/// narrowed to one key when `key` is given.
fn scope_for(caller: &crate::application::auth::Principal, key: Option<i64>) -> RequestScope {
    RequestScope {
        user_id: (!caller.permissions.has("usage.read_all")).then_some(caller.user_id),
        api_key_id: key,
    }
}

#[utoipa::path(
    get,
    path = "/admin/requests/recent",
    params(
        ("limit" = Option<u32>, Query, description = "Max rows to return"),
        ("offset" = Option<u32>, Query, description = "Row offset for pagination"),
        ("key" = Option<i64>, Query, description = "Only requests made with this API key id"),
    ),
    responses(
        (status = 200, description = "Recent request log entries", body = RecentRequestsResponse),
        (status = 500, description = "Internal error"),
    ),
    tag = "Admin"
)]
async fn recent_handler(
    State(s): State<AdminState>,
    axum::Extension(caller): axum::Extension<crate::application::auth::Principal>,
    Query(params): Query<RecentParams>,
) -> Result<Json<RecentRequestsResponse>, ProxyError> {
    let scope = scope_for(&caller, params.key);
    Ok(Json(
        s.get_recent
            .execute(params.limit, params.offset, scope)
            .await?,
    ))
}

#[derive(Debug, Deserialize)]
pub struct UsageSummaryQuery {
    pub from: i64,
    pub to: i64,
    pub key: Option<i64>,
}

#[utoipa::path(
    get,
    path = "/admin/usage/summary",
    params(
        ("from" = i64, Query, description = "Start timestamp (epoch ms)"),
        ("to" = i64, Query, description = "End timestamp (epoch ms)"),
        ("key" = Option<i64>, Query, description = "Only requests made with this API key id"),
    ),
    responses(
        (status = 200, description = "Aggregate usage summary", body = UsageSummaryResponse),
        (status = 500, description = "Internal error"),
    ),
    tag = "Usage"
)]
async fn usage_summary_handler(
    State(uc): State<Arc<GetUsageSummary>>,
    axum::Extension(caller): axum::Extension<crate::application::auth::Principal>,
    Query(q): Query<UsageSummaryQuery>,
) -> Result<Json<UsageSummaryResponse>, ProxyError> {
    let scope = scope_for(&caller, q.key);
    Ok(Json(uc.execute(q.from, q.to, scope).await?))
}

#[utoipa::path(
    post,
    path = "/admin/credentials/{name}/test",
    params(
        ("name" = String, Path, description = "Credential name"),
    ),
    request_body = TestProviderRequest,
    responses(
        (status = 200, description = "Credential test result", body = TestProviderResponse),
    ),
    tag = "Credentials"
)]
async fn test_credential_handler(
    State(s): State<AdminState>,
    Path(name): Path<String>,
    Json(req): Json<TestProviderRequest>,
) -> Json<TestProviderResponse> {
    Json(s.test_credential.execute(&name, &req.model).await)
}

#[utoipa::path(
    post,
    path = "/admin/oauth/anthropic/start",
    request_body = StartOAuthRequest,
    responses(
        (status = 200, description = "OAuth authorization URL", body = StartOAuthResponse),
    ),
    tag = "OAuth"
)]
async fn oauth_start_handler(
    State(s): State<AdminState>,
    Json(_req): Json<StartOAuthRequest>,
) -> Json<StartOAuthResponse> {
    Json(s.start_oauth.execute())
}

#[utoipa::path(
    post,
    path = "/admin/oauth/anthropic/complete",
    request_body = CompleteOAuthRequest,
    responses(
        (status = 200, description = "OAuth completion result", body = CompleteOAuthResponse),
    ),
    tag = "OAuth"
)]
async fn oauth_complete_handler(
    State(s): State<AdminState>,
    Json(req): Json<CompleteOAuthRequest>,
) -> Json<CompleteOAuthResponse> {
    Json(s.complete_oauth.execute(req).await)
}

#[utoipa::path(
    post,
    path = "/admin/oauth/openai/start",
    request_body = StartOAuthRequest,
    responses(
        (status = 200, description = "OAuth authorization URL", body = StartOAuthResponse),
    ),
    tag = "OAuth"
)]
async fn openai_oauth_start_handler(
    State(s): State<AdminState>,
    Json(_req): Json<StartOAuthRequest>,
) -> Json<StartOAuthResponse> {
    Json(s.start_openai_oauth.execute())
}

#[utoipa::path(
    post,
    path = "/admin/oauth/openai/complete",
    request_body = CompleteOAuthRequest,
    responses(
        (status = 200, description = "OAuth completion result", body = CompleteOAuthResponse),
    ),
    tag = "OAuth"
)]
async fn openai_oauth_complete_handler(
    State(s): State<AdminState>,
    Json(req): Json<CompleteOAuthRequest>,
) -> Json<CompleteOAuthResponse> {
    Json(s.complete_openai_oauth.execute(req).await)
}

#[utoipa::path(
    post,
    path = "/admin/oauth/muse/start",
    request_body = StartOAuthRequest,
    responses(
        (status = 200, description = "Device login started: open `authorization_url` and enter `user_code`", body = StartOAuthResponse),
        (status = 502, description = "Meta refused or was unreachable", body = ApiError),
    ),
    tag = "OAuth"
)]
async fn muse_login_start_handler(
    State(s): State<AdminState>,
    Json(_req): Json<StartOAuthRequest>,
) -> Result<Json<StartOAuthResponse>, (axum::http::StatusCode, Json<ApiError>)> {
    s.start_muse_login
        .execute()
        .await
        .map(Json)
        .map_err(|error| {
            (
                axum::http::StatusCode::BAD_GATEWAY,
                Json(ApiError { error }),
            )
        })
}

#[utoipa::path(
    post,
    path = "/admin/oauth/muse/complete",
    request_body = CompleteOAuthRequest,
    responses(
        (status = 200, description = "Device login result; `pending` means not approved yet", body = CompleteOAuthResponse),
    ),
    tag = "OAuth"
)]
async fn muse_login_complete_handler(
    State(s): State<AdminState>,
    Json(req): Json<CompleteOAuthRequest>,
) -> Json<CompleteOAuthResponse> {
    Json(s.complete_muse_login.execute(req).await)
}

#[utoipa::path(
    get,
    path = "/admin/quota/status",
    responses(
        (status = 200, description = "Per-provider quota health", body = QuotaStatusListDto),
    ),
    tag = "Usage"
)]
async fn quota_status_handler(State(s): State<AdminState>) -> Json<QuotaStatusListDto> {
    Json(s.quota_status.execute())
}

#[utoipa::path(
    get,
    path = "/admin/account/usage",
    responses(
        (status = 200, description = "Provider account balances and quota", body = AccountUsageResponse),
    ),
    tag = "Usage"
)]
async fn account_usage_handler(
    State(uc): State<Arc<GetAccountUsage>>,
) -> Json<AccountUsageResponse> {
    Json(uc.execute().await)
}
