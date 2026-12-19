//! HTTP handlers — thin axum glue over HandleMessages.
//!
//! Two routes share the same use case but differ in `ApiFormat`:
//! - `/v1/messages` → Anthropic Messages API
//! - `/v1/messages/count_tokens` → Anthropic Token Count API
//! - `/v1/chat/completions` → OpenAI Chat Completions API
//! - `/v1/models` → model list (OpenAI or Anthropic shape)
//! - `/v1/responses` → OpenAI Responses API, translated to Chat Completions

use crate::application::ports::ApiFormat;
use crate::application::use_cases::{
    CountTokensInput, HandleMessages, HandleMessagesInput, HandleMessagesOutput, ListModels,
};
use crate::frameworks::error::ProxyError;
use crate::frameworks::openapi::{
    AnthropicMessagesRequest, CountTokensRequest, OpenAIChatRequest, ResponsesRequest,
};
use crate::frameworks::stream::TeedStream;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderName, StatusCode};
use axum::response::Response;
use std::sync::Arc;

const BODY_LIMIT: usize = 10 * 1024 * 1024;

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "host",
    "content-length",
    // The proxy always serves an identity-encoded body (it buffers, filters or
    // translates upstream payloads), so an upstream `content-encoding` must
    // never reach the client — it would try to decompress plain bytes.
    "content-encoding",
];

#[utoipa::path(
    post,
    path = "/v1/messages",
    request_body = AnthropicMessagesRequest,
    responses(
        (status = 200, description = "Message response (streaming or buffered JSON)"),
        (status = 400, description = "Bad request — invalid body or missing fields"),
        (status = 429, description = "Rate limited — all providers in pool are throttled"),
        (status = 502, description = "Upstream provider error"),
    ),
    tag = "Proxy"
)]
pub async fn messages(
    State(use_case): State<Arc<HandleMessages>>,
    req: Request,
) -> Result<Response, ProxyError> {
    let caller = crate::frameworks::auth::principal(&req)?;
    let (parts, body) = req.into_parts();
    let body_bytes = axum::body::to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|e| ProxyError::BadRequest(format!("body read: {e}")))?;

    let output = use_case
        .execute(HandleMessagesInput {
            headers: parts.headers,
            body: body_bytes,
            api_format: ApiFormat::Anthropic,
            caller,
        })
        .await?;

    Ok(match output {
        HandleMessagesOutput::Buffered {
            status,
            headers,
            body,
        } => build_response(status, headers, Body::from(body)),
        HandleMessagesOutput::Streaming {
            status,
            headers,
            body,
            usage_parser,
            on_finish,
        } => {
            let teed = TeedStream::new(body, usage_parser, on_finish);
            build_response(status, headers, Body::from_stream(teed))
        }
    })
}

#[utoipa::path(
    post,
    path = "/v1/messages/count_tokens",
    request_body = CountTokensRequest,
    responses(
        (status = 200, description = "Token count estimate"),
        (status = 400, description = "Bad request"),
        (status = 502, description = "Upstream provider error"),
    ),
    tag = "Proxy"
)]
/// Handles `POST /v1/messages/count_tokens` — forwards the token counting
/// request to the upstream provider. Claude Code requires this endpoint;
/// without it, clients get a 404 "Not Found" error.
pub async fn count_tokens(
    State(use_case): State<Arc<HandleMessages>>,
    req: Request,
) -> Result<Response, ProxyError> {
    let caller = crate::frameworks::auth::principal(&req)?;
    let (parts, body) = req.into_parts();
    let body_bytes = axum::body::to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|e| ProxyError::BadRequest(format!("body read: {e}")))?;

    let output = use_case
        .count_tokens(CountTokensInput {
            headers: parts.headers,
            body: body_bytes,
            caller,
        })
        .await?;

    Ok(build_response(
        output.status,
        output.headers,
        Body::from(output.body),
    ))
}

#[utoipa::path(
    post,
    path = "/v1/chat/completions",
    request_body = OpenAIChatRequest,
    responses(
        (status = 200, description = "Chat completion response (streaming or buffered)"),
        (status = 400, description = "Bad request — invalid body or missing fields"),
        (status = 429, description = "Rate limited"),
        (status = 502, description = "Upstream provider error"),
    ),
    tag = "Proxy"
)]
pub async fn chat_completions(
    State(use_case): State<Arc<HandleMessages>>,
    req: Request,
) -> Result<Response, ProxyError> {
    let caller = crate::frameworks::auth::principal(&req)?;
    let (parts, body) = req.into_parts();
    let body_bytes = axum::body::to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|e| ProxyError::BadRequest(format!("body read: {e}")))?;

    let output = use_case
        .execute(HandleMessagesInput {
            headers: parts.headers,
            body: body_bytes,
            api_format: ApiFormat::OpenAI,
            caller,
        })
        .await?;

    Ok(match output {
        HandleMessagesOutput::Buffered {
            status,
            headers,
            body,
        } => build_response(status, headers, Body::from(body)),
        HandleMessagesOutput::Streaming {
            status,
            headers,
            body,
            usage_parser,
            on_finish,
        } => {
            let teed = TeedStream::new(body, usage_parser, on_finish);
            build_response(status, headers, Body::from_stream(teed))
        }
    })
}

#[utoipa::path(
    post,
    path = "/v1/responses",
    request_body = ResponsesRequest,
    responses(
        (status = 200, description = "Response object, or Responses API SSE events when `stream` is true"),
        (status = 400, description = "Bad request — invalid body or unsupported feature (e.g. previous_response_id)"),
        (status = 429, description = "Rate limited"),
        (status = 502, description = "Upstream provider error"),
    ),
    tag = "Proxy"
)]
pub async fn responses(
    State(use_case): State<Arc<HandleMessages>>,
    req: Request,
) -> Result<Response, ProxyError> {
    use crate::adapters::translation::responses_to_chat;
    let caller = crate::frameworks::auth::principal(&req)?;
    let (parts, body) = req.into_parts();
    let body_bytes = axum::body::to_bytes(body, BODY_LIMIT)
        .await
        .map_err(|e| ProxyError::BadRequest(format!("body read: {e}")))?;
    let chat = responses_to_chat::translate_request(&body_bytes)?;
    let model = serde_json::from_slice::<serde_json::Value>(&body_bytes)
        .ok()
        .and_then(|v| v["model"].as_str().map(str::to_string))
        .unwrap_or_default();

    let output = use_case
        .execute(HandleMessagesInput {
            headers: parts.headers,
            body: chat.into(),
            api_format: ApiFormat::OpenAI,
            caller,
        })
        .await?;

    Ok(match output {
        HandleMessagesOutput::Buffered {
            status,
            mut headers,
            body,
        } => {
            // Errors pass through as the upstream sent them.
            if !(200..300).contains(&status) {
                return Ok(build_response(status, headers, Body::from(body)));
            }
            headers.remove(axum::http::header::CONTENT_TYPE);
            headers.insert(
                axum::http::header::CONTENT_TYPE,
                axum::http::HeaderValue::from_static("application/json"),
            );
            match responses_to_chat::translate_response(&body, &model) {
                Ok(translated) => build_response(status, headers, Body::from(translated)),
                // The upstream answered (and was billed, so the request log
                // keeps it as completed) but its body isn't a chat completion:
                // that is the upstream's fault, not the client's.
                Err(e) => {
                    tracing::warn!(error = %e, "responses: upstream chat body not translatable");
                    let body = serde_json::json!({
                        "error": {
                            "type": "upstream_error",
                            "message": format!("upstream response could not be translated: {e}"),
                        }
                    });
                    build_response(502, headers, Body::from(body.to_string()))
                }
            }
        }
        HandleMessagesOutput::Streaming {
            status,
            mut headers,
            body,
            usage_parser,
            on_finish,
        } => {
            // Usage is parsed from the chat stream, before translation.
            let teed: crate::application::ports::BoxedByteStream =
                Box::pin(TeedStream::new(body, usage_parser, on_finish));
            let stream = if (200..300).contains(&status) {
                headers.insert(
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("text/event-stream"),
                );
                responses_to_chat::wrap_chat_stream_as_responses(teed, model)
            } else {
                teed
            };
            build_response(status, headers, Body::from_stream(stream))
        }
    })
}

#[utoipa::path(
    get,
    path = "/v1/models",
    params(
        ("anthropic-version" = Option<String>, Header,
         description = "When present, the list uses the Anthropic Models API shape"),
    ),
    responses(
        (status = 200, description = "Every model name (exact and wildcard patterns), OpenAI `list` shape (Anthropic shape when `anthropic-version` is sent)"),
    ),
    tag = "Proxy"
)]
pub async fn list_models(
    State(use_case): State<Arc<ListModels>>,
    axum::Extension(caller): axum::Extension<crate::application::auth::Principal>,
    headers: axum::http::HeaderMap,
) -> axum::Json<serde_json::Value> {
    use serde_json::json;
    let models = use_case.execute(&caller);
    if headers.contains_key("anthropic-version") {
        let data: Vec<_> = models
            .iter()
            .map(|m| {
                json!({
                    "type": "model",
                    "id": m.id,
                    "display_name": m.id,
                    "created_at": "1970-01-01T00:00:00Z",
                })
            })
            .collect();
        return axum::Json(json!({
            "data": data,
            "has_more": false,
            "first_id": models.first().map(|m| &m.id),
            "last_id": models.last().map(|m| &m.id),
        }));
    }
    let data: Vec<_> = models
        .iter()
        .map(|m| json!({"id": m.id, "object": "model", "created": 0, "owned_by": m.owned_by}))
        .collect();
    axum::Json(json!({"object": "list", "data": data}))
}

fn build_response(status: u16, upstream_headers: axum::http::HeaderMap, body: Body) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (k, v) in upstream_headers.iter() {
        if HOP_BY_HOP.contains(&k.as_str()) {
            continue;
        }
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_str().as_bytes()),
            axum::http::HeaderValue::from_bytes(v.as_bytes()),
        ) {
            headers.insert(name, val);
        }
    }
    response
}
