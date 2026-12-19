//! OpenAPI spec generation for the llm-hub server.

use axum::Router;
use utoipa::OpenApi;

// ── Typed schemas for proxy endpoints (documentation-only) ──────────

/// Request body for `POST /v1/messages` (Anthropic Messages API).
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub struct AnthropicMessagesRequest {
    /// Model identifier (e.g. "claude-sonnet-4-20250514", "glm-5").
    pub model: String,
    /// Conversation messages.
    pub messages: Vec<AnthropicMessage>,
    /// Maximum tokens to generate.
    pub max_tokens: u32,
    /// Enable server-sent events streaming.
    #[serde(default)]
    pub stream: Option<bool>,
    /// System prompt.
    #[serde(default)]
    pub system: Option<String>,
    /// Sampling temperature (0.0–1.0).
    #[serde(default)]
    pub temperature: Option<f64>,
    /// Top-p nucleus sampling.
    #[serde(default)]
    pub top_p: Option<f64>,
    /// Stop sequences.
    #[serde(default)]
    pub stop_sequences: Option<Vec<String>>,
}

/// A single message in an Anthropic conversation.
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub struct AnthropicMessage {
    /// Role: "user" or "assistant".
    pub role: String,
    /// Message content (string or array of content blocks).
    pub content: serde_json::Value,
}

/// Request body for `POST /v1/chat/completions` (OpenAI Chat API).
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub struct OpenAIChatRequest {
    /// Model identifier. Use `credential/model` namespace syntax to override routing.
    pub model: String,
    /// Conversation messages.
    pub messages: Vec<OpenAIChatMessage>,
    /// Maximum tokens to generate.
    #[serde(default)]
    pub max_tokens: Option<u32>,
    /// Enable server-sent events streaming.
    #[serde(default)]
    pub stream: Option<bool>,
    /// Sampling temperature (0.0–2.0).
    #[serde(default)]
    pub temperature: Option<f64>,
    /// Top-p nucleus sampling.
    #[serde(default)]
    pub top_p: Option<f64>,
}

/// A single message in an OpenAI chat conversation.
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub struct OpenAIChatMessage {
    /// Role: "system", "user", "assistant", or "tool".
    pub role: String,
    /// Message content.
    pub content: serde_json::Value,
}

/// Request body for `POST /v1/responses` (OpenAI Responses API). Served by
/// translation to Chat Completions; stored responses
/// (`previous_response_id`) and non-function tools are not supported.
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub struct ResponsesRequest {
    /// Model identifier or alias.
    pub model: String,
    /// A user message string, or an array of input items (`message`,
    /// `function_call`, `function_call_output`).
    pub input: serde_json::Value,
    /// System instructions.
    #[serde(default)]
    pub instructions: Option<String>,
    /// Maximum output tokens.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Stream Responses API events.
    #[serde(default)]
    pub stream: Option<bool>,
    /// Function tools.
    #[serde(default)]
    pub tools: Option<Vec<serde_json::Value>>,
}

/// Request body for `POST /v1/messages/count_tokens`.
#[derive(serde::Deserialize, utoipa::ToSchema)]
pub struct CountTokensRequest {
    /// Model identifier.
    pub model: String,
    /// Messages to count tokens for.
    pub messages: Vec<AnthropicMessage>,
    /// System prompt (included in count).
    #[serde(default)]
    pub system: Option<String>,
}

// ── OpenAPI spec ─────────────────────────────────────────────────────

/// llm-hub API — all endpoints.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "llm-hub API",
        version = "1.0.0",
        description = "HTTP proxy for LLM providers with usage capture, routing, and admin dashboard."
    ),
    tags(
        (name = "Proxy", description = "LLM proxy endpoints"),
        (name = "Admin", description = "Configuration and status"),
        (name = "Usage", description = "Usage metrics and quotas"),
        (name = "Credentials", description = "Upstream account and key management"),
        (name = "OAuth", description = "OAuth authentication flows"),
        (name = "Auth", description = "Login sessions"),
        (name = "Access", description = "API keys, users and roles"),
    ),
    paths(
        crate::frameworks::access::login_handler,
        crate::frameworks::access::logout_handler,
        crate::frameworks::access::me_handler,
        crate::frameworks::access::list_keys_handler,
        crate::frameworks::access::create_key_handler,
        crate::frameworks::access::revoke_key_handler,
        crate::frameworks::access::list_users_handler,
        crate::frameworks::access::create_user_handler,
        crate::frameworks::access::update_user_handler,
        crate::frameworks::access::list_roles_handler,
        crate::frameworks::access::create_role_handler,
        crate::frameworks::access::update_role_handler,
        crate::frameworks::access::delete_role_handler,
        crate::frameworks::access::permissions_handler,
        crate::frameworks::handler::messages,
        crate::frameworks::handler::count_tokens,
        crate::frameworks::handler::chat_completions,
        crate::frameworks::handler::list_models,
        crate::frameworks::handler::responses,
        crate::frameworks::admin::status_handler,
        crate::frameworks::admin::get_config_handler,
        crate::frameworks::admin::credential_kinds_handler,
        crate::frameworks::admin::update_config_handler,
        crate::frameworks::admin::create_credential_handler,
        crate::frameworks::admin::update_credential_handler,
        crate::frameworks::admin::delete_credential_handler,
        crate::frameworks::admin::update_quota_handler,
        crate::frameworks::admin::update_models_handler,
        crate::frameworks::admin::metrics_handler,
        crate::frameworks::admin::update_settings_handler,
        crate::frameworks::admin::recent_handler,
        crate::frameworks::admin::usage_summary_handler,
        crate::frameworks::collected::ingest_handler,
        crate::frameworks::collected::summary_handler,
        crate::frameworks::admin::account_usage_handler,
        crate::frameworks::admin::quota_status_handler,
        crate::frameworks::admin::test_credential_handler,
        crate::frameworks::admin::oauth_start_handler,
        crate::frameworks::admin::oauth_complete_handler,
        crate::frameworks::admin::openai_oauth_start_handler,
        crate::frameworks::admin::openai_oauth_complete_handler,
        crate::frameworks::admin::muse_login_start_handler,
        crate::frameworks::admin::muse_login_complete_handler,
    ),
    components(
        schemas(
            hub_api::LoginRequest,
            hub_api::LoginResponse,
            hub_api::MeResponse,
            hub_api::ApiKeyPayload,
            hub_api::CreateApiKeyRequest,
            hub_api::CreateApiKeyResponse,
            hub_api::UserPayload,
            hub_api::CreateUserRequest,
            hub_api::UpdateUserRequest,
            hub_api::RolePayload,
            hub_api::RoleRequest,
            hub_api::PermissionCatalogue,
            // Proxy endpoint schemas
            AnthropicMessagesRequest,
            AnthropicMessage,
            OpenAIChatRequest,
            OpenAIChatMessage,
            CountTokensRequest,
            ResponsesRequest,
            // Admin API schemas — all from hub-api
            hub_api::StatusResponse,
            hub_api::ConfigPayload,
            hub_api::CredentialPayload,
            hub_api::AuthPayload,
            hub_api::RoutingStrategyPayload,
            hub_api::AffinityPayload,
            hub_api::QuotaPayload,
            hub_api::RecentRequestsResponse,
            hub_api::RecentRequestItem,
            hub_api::TestProviderRequest,
            hub_api::TestProviderResponse,
            hub_api::StartOAuthRequest,
            hub_api::StartOAuthResponse,
            hub_api::CompleteOAuthRequest,
            hub_api::CompleteOAuthResponse,
            hub_api::UsageSummaryResponse,
            hub_api::IngestRequest,
            hub_api::IngestRow,
            hub_api::IngestResponse,
            hub_api::CollectedUsageSummaryResponse,
            hub_api::CollectedTotalItem,
            hub_api::DailyUsageRow,
            hub_api::ModelUsageRow,
            hub_api::QuotaStatusListDto,
            hub_api::QuotaStatusDto,
            hub_api::QuotaMetricDto,
            hub_api::QuotaMetricState,
            hub_api::AccountUsageResponse,
            hub_api::ProviderAccountUsageDto,
            hub_api::ProviderUsageStatus,
            hub_api::UsageWindowDto,
            hub_api::UsageSubItemDto,
            hub_api::ModelBreakdownItemDto,
            hub_api::ModelUsageDto,
            hub_api::ApiError,
            hub_api::ErrorEnvelope,
            hub_api::ErrorDetail,
            hub_api::CredentialUpdateRequest,
            hub_api::RouterSettingsPayload,
            hub_api::QuotaSectionPayload,
            hub_api::ModelsSectionPayload,
            hub_api::ModelEntryPayload,
            hub_api::ModelTargetPayload,
            hub_api::SettingsPayload,
            hub_api::CredentialKindsResponse,
            hub_api::CredentialKindInfo,
            hub_api::SuggestedModel,
        )
    ),
)]
pub struct ApiDoc;

pub fn build_openapi_spec() -> utoipa::openapi::OpenApi {
    ApiDoc::openapi()
}

pub fn build_docs_app() -> Router {
    use utoipa_redoc::Servable as _;
    use utoipa_swagger_ui::SwaggerUi;

    let spec = build_openapi_spec();

    Router::new()
        .merge(SwaggerUi::new("/swagger-ui").url("/api-docs/openapi.json", spec.clone()))
        .merge(utoipa_redoc::Redoc::with_url("/redoc", spec))
}
