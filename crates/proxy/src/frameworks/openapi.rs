//! OpenAPI spec generation for the CLI Router Proxy.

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

/// CLI Router Proxy API — all endpoints.
#[derive(OpenApi)]
#[openapi(
    info(
        title = "CLI Router Proxy API",
        version = "1.0.0",
        description = "HTTP proxy for LLM providers with usage capture, routing, and admin dashboard."
    ),
    tags(
        (name = "Proxy", description = "LLM proxy endpoints"),
        (name = "Admin", description = "Configuration and status"),
        (name = "Usage", description = "Usage metrics and quotas"),
        (name = "Credentials", description = "Upstream account and key management"),
        (name = "OAuth", description = "OAuth authentication flows"),
        (name = "Muse video", description = "muse.ai video bridge (Chrome extension + MCP tools)"),
    ),
    paths(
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
        crate::frameworks::admin::account_usage_handler,
        crate::frameworks::admin::quota_status_handler,
        crate::frameworks::admin::test_credential_handler,
        crate::frameworks::admin::oauth_start_handler,
        crate::frameworks::admin::oauth_complete_handler,
        crate::frameworks::admin::openai_oauth_start_handler,
        crate::frameworks::admin::openai_oauth_complete_handler,
        crate::frameworks::admin::muse_login_start_handler,
        crate::frameworks::admin::muse_login_complete_handler,
        crate::frameworks::muse_bridge::info_handler,
        crate::frameworks::muse_bridge::rotate_tokens_handler,
        crate::frameworks::muse_bridge::settings_handler,
    ),
    components(
        schemas(
            // Proxy endpoint schemas
            AnthropicMessagesRequest,
            AnthropicMessage,
            OpenAIChatRequest,
            OpenAIChatMessage,
            CountTokensRequest,
            ResponsesRequest,
            // Admin API schemas — all from proxy-admin-api
            proxy_admin_api::StatusResponse,
            proxy_admin_api::ConfigPayload,
            proxy_admin_api::CredentialPayload,
            proxy_admin_api::AuthPayload,
            proxy_admin_api::RoutingStrategyPayload,
            proxy_admin_api::AffinityPayload,
            proxy_admin_api::QuotaPayload,
            proxy_admin_api::RecentRequestsResponse,
            proxy_admin_api::RecentRequestItem,
            proxy_admin_api::TestProviderRequest,
            proxy_admin_api::TestProviderResponse,
            proxy_admin_api::StartOAuthRequest,
            proxy_admin_api::StartOAuthResponse,
            proxy_admin_api::CompleteOAuthRequest,
            proxy_admin_api::CompleteOAuthResponse,
            proxy_admin_api::UsageSummaryResponse,
            proxy_admin_api::DailyUsageRow,
            proxy_admin_api::ModelUsageRow,
            proxy_admin_api::QuotaStatusListDto,
            proxy_admin_api::QuotaStatusDto,
            proxy_admin_api::QuotaMetricDto,
            proxy_admin_api::QuotaMetricState,
            proxy_admin_api::AccountUsageResponse,
            proxy_admin_api::ProviderAccountUsageDto,
            proxy_admin_api::ProviderUsageStatus,
            proxy_admin_api::UsageWindowDto,
            proxy_admin_api::UsageSubItemDto,
            proxy_admin_api::ModelBreakdownItemDto,
            proxy_admin_api::ModelUsageDto,
            proxy_admin_api::ApiError,
            proxy_admin_api::ErrorEnvelope,
            proxy_admin_api::ErrorDetail,
            proxy_admin_api::CredentialUpdateRequest,
            proxy_admin_api::RouterSettingsPayload,
            proxy_admin_api::QuotaSectionPayload,
            proxy_admin_api::ModelsSectionPayload,
            proxy_admin_api::MuseBridgeInfo,
            proxy_admin_api::MuseBridgeStatusDto,
            proxy_admin_api::MuseVideoJobDto,
            proxy_admin_api::MuseBridgeSettingsRequest,
            proxy_admin_api::ModelEntryPayload,
            proxy_admin_api::ModelTargetPayload,
            proxy_admin_api::SettingsPayload,
            proxy_admin_api::CredentialKindsResponse,
            proxy_admin_api::CredentialKindInfo,
            proxy_admin_api::SuggestedModel,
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
