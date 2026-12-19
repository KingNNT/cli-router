//! Build the axum Router with all proxy routes.
//!
//! Three route groups live behind the same listener:
//! - `POST /v1/messages` — data path (proxied to upstream LLM provider)
//! - `POST /v1/messages/count_tokens` — token counting (required by clients
//!   like Claude Code)
//! - `POST /v1/chat/completions` — OpenAI-compatible data path
//! - `GET /v1/models` — model names clients can request
//! - `POST /v1/responses` — OpenAI Responses API (via Chat Completions)
//! - `/admin/*` — control plane (status, config CRUD, recent requests, ping)
//! - `/swagger-ui`, `/redoc`, `/api-docs` — interactive API docs
//!
//! Each group has its own state — `Arc<HandleMessages>` for the data path,
//! `AdminState` for admin — merged into one `Router<()>`.

use crate::application::use_cases::{HandleMessages, ListModels};
use crate::frameworks::admin::{AdminState, build_admin_router};
use crate::frameworks::auth::require_api_key;
use crate::frameworks::handler::{
    chat_completions, count_tokens, list_models, messages, responses,
};
use crate::frameworks::openapi::build_docs_app;
use axum::{
    Router,
    routing::{get, post},
};
use std::sync::Arc;
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::trace::TraceLayer;

pub fn build_router(use_case: Arc<HandleMessages>, admin: AdminState) -> Router {
    let id_layer = SetRequestIdLayer::new(
        axum::http::HeaderName::from_static("x-request-id"),
        MakeRequestUuid,
    );
    let key_auth =
        axum::middleware::from_fn_with_state(admin.authenticator.clone(), require_api_key);
    let data = Router::new()
        .route("/v1/messages", post(messages))
        .route("/v1/messages/count_tokens", post(count_tokens))
        .route("/v1/chat/completions", post(chat_completions))
        .route("/v1/responses", post(responses))
        .with_state(use_case);
    let models = Router::new()
        .route("/v1/models", get(list_models))
        .with_state(Arc::new(ListModels::new(admin.get_config.config())));
    let v1 = data.merge(models).route_layer(key_auth);
    let collected = crate::frameworks::collected::build_collected_router(
        admin.collected_usage.clone(),
        admin.authenticator.clone(),
    );
    let health = Router::new().route("/healthz", get(|| async { "ok" }));
    v1.merge(health)
        .merge(collected)
        .merge(build_admin_router(admin))
        .merge(build_docs_app())
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(id_layer)
        .layer(TraceLayer::new_for_http())
}
