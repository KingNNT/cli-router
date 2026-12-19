//! HTTP surface of the muse.ai video bridge: the extension's WebSocket, the
//! finished-video files, the admin endpoints, and the MCP endpoint (in
//! `frameworks::mcp`). Every route keeps the loopback Host check.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures::{SinkExt, StreamExt};
use proxy_admin_api::{
    MuseBridgeInfo, MuseBridgeSettingsRequest, MuseBridgeStatusDto, MuseVideoJobDto,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::adapters::bridge::BridgeHub;
use crate::adapters::bridge::protocol::{FromExtension, ToExtension};
use crate::application::errors::ProxyError;
use crate::application::ports::{BridgeStatus, MuseBridgeSettings};
use crate::application::use_cases::{JobView, MuseVideoJobs};
use crate::frameworks::host_guard::loopback_host_guard;

/// Largest WebSocket frame from the extension (chunks are ≤ 512 KiB decoded).
const MAX_WS_MESSAGE: usize = 2 * 1024 * 1024;
const HEARTBEAT: Duration = Duration::from_secs(20);
const HELLO_WITHIN: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct MuseState {
    pub hub: Arc<BridgeHub>,
    pub jobs: Arc<MuseVideoJobs>,
    pub settings: Arc<dyn MuseBridgeSettings>,
    /// How long `muse_generate_video` waits before returning a job id.
    pub generate_wait: Duration,
}

pub fn build_muse_router(state: MuseState) -> Router {
    Router::new()
        .route("/bridge/muse-web/ws", get(ws_handler))
        .route("/muse-videos/:name", get(video_handler))
        .route("/admin/bridge/muse-web", get(info_handler))
        .route(
            "/admin/bridge/muse-web/tokens/rotate",
            post(rotate_tokens_handler),
        )
        .route("/admin/bridge/muse-web/settings", put(settings_handler))
        .route(
            "/mcp",
            post(crate::frameworks::mcp::mcp_handler)
                .fallback(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .layer(axum::middleware::from_fn(loopback_host_guard))
        .with_state(state)
}

/// Compare secrets by their SHA-256 digests so timing does not reveal how
/// many leading bytes matched.
pub fn token_matches(given: &str, expected: &str) -> bool {
    !expected.is_empty() && Sha256::digest(given.as_bytes()) == Sha256::digest(expected.as_bytes())
}

#[derive(Deserialize)]
struct WsQuery {
    #[serde(default)]
    token: String,
}

async fn ws_handler(
    State(s): State<MuseState>,
    Query(q): Query<WsQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let expected = match s.settings.bridge_token() {
        Ok(t) => t,
        Err(e) => return e.into_response(),
    };
    if !token_matches(&q.token, &expected) {
        return (StatusCode::UNAUTHORIZED, "bad bridge token").into_response();
    }
    let from_extension = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|o| o.starts_with("chrome-extension://"));
    if !from_extension {
        return (
            StatusCode::FORBIDDEN,
            "only the Chrome extension may connect",
        )
            .into_response();
    }
    let hub = s.hub.clone();
    ws.max_message_size(MAX_WS_MESSAGE)
        .on_upgrade(move |socket| run_session(hub, socket))
}

fn parse(text: &str) -> Option<FromExtension> {
    match serde_json::from_str(text) {
        Ok(m) => Some(m),
        Err(e) => {
            tracing::warn!(error = %e, "muse bridge: unreadable frame from extension");
            None
        }
    }
}

async fn run_session(hub: Arc<BridgeHub>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let hello = tokio::time::timeout(HELLO_WITHIN, stream.next()).await;
    let Ok(Some(Ok(Message::Text(text)))) = hello else {
        return;
    };
    let Some(FromExtension::Hello { version, tab }) = parse(&text) else {
        return;
    };
    tracing::info!(%version, ?tab, "muse bridge: extension connected");
    let (session, mut frames) = hub.connect(version, tab);
    let mut heartbeat = tokio::time::interval(HEARTBEAT);
    heartbeat.tick().await;
    loop {
        tokio::select! {
            frame = frames.recv() => {
                // None: this session was replaced or dropped.
                let Some(frame) = frame else { break };
                let Ok(text) = serde_json::to_string(&frame) else { continue };
                if sink.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
            msg = stream.next() => match msg {
                Some(Ok(Message::Text(text))) => {
                    if let Some(m) = parse(&text) {
                        hub.on_message(session, m);
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            _ = heartbeat.tick() => {
                let ping = serde_json::to_string(&ToExtension::Ping).unwrap_or_default();
                if sink.send(Message::Text(ping)).await.is_err() {
                    break;
                }
            }
        }
    }
    let _ = sink.close().await;
    hub.disconnect(session);
    tracing::info!("muse bridge: extension disconnected");
}

/// `<YYYYMMDD>-<HHMMSS>-<8 hex>.(mp4|webm|bin)` — the names `FsVideoFiles`
/// writes. Anything else (including `..` or `/`) is not served.
pub fn is_video_file_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let parts: Vec<&str> = stem.split('-').collect();
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    matches!(ext, "mp4" | "webm" | "bin")
        && parts.len() == 3
        && digits(parts[0], 8)
        && digits(parts[1], 6)
        && parts[2].len() == 8
        && parts[2].bytes().all(|b| b.is_ascii_hexdigit())
}

async fn video_handler(State(s): State<MuseState>, Path(name): Path<String>) -> Response {
    if !is_video_file_name(&name) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = s.jobs.videos_dir().join(&name);
    let Ok(file) = tokio::fs::File::open(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = match name.rsplit_once('.').map(|(_, e)| e) {
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        _ => "application/octet-stream",
    };
    let len = file.metadata().await.map(|m| m.len()).ok();
    let body = axum::body::Body::from_stream(tokio_util::io::ReaderStream::new(file));
    let mut resp = (StatusCode::OK, [(header::CONTENT_TYPE, mime)], body).into_response();
    if let Some(len) = len
        && let Ok(v) = header::HeaderValue::from_str(&len.to_string())
    {
        resp.headers_mut().insert(header::CONTENT_LENGTH, v);
    }
    resp
}

pub fn status_dto(st: BridgeStatus) -> MuseBridgeStatusDto {
    MuseBridgeStatusDto {
        connected: st.connected,
        extension_version: st.extension_version,
        tab: st.tab.and_then(|t| {
            serde_json::to_value(t)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
        }),
        busy: st.busy,
        queue_len: st.queue_len as u32,
        last_error: st.last_error,
    }
}

pub fn job_dto(v: JobView) -> MuseVideoJobDto {
    MuseVideoJobDto {
        job_id: v.job_id,
        state: serde_json::to_value(v.state)
            .ok()
            .and_then(|s| s.as_str().map(str::to_string))
            .unwrap_or_default(),
        progress: v.progress,
        prompt: v.prompt,
        created_at_ms: v.created_at_ms,
        path: v.path,
        file_name: v.file_name,
        reply_text: v.reply_text,
        error_code: v.error_code,
        error: v.error,
    }
}

fn info(s: &MuseState) -> Result<MuseBridgeInfo, ProxyError> {
    Ok(MuseBridgeInfo {
        status: status_dto(s.jobs.bridge_status()),
        bridge_token: s.settings.bridge_token()?,
        mcp_token: s.settings.mcp_token()?,
        job_timeout_secs: s.settings.job_timeout_secs()?,
        videos_dir: s.jobs.videos_dir().display().to_string(),
        inputs_dir: s.jobs.inputs_dir().display().to_string(),
        recent: s.jobs.list(20).into_iter().map(job_dto).collect(),
    })
}

#[utoipa::path(
    get,
    path = "/admin/bridge/muse-web",
    responses(
        (status = 200, description = "Muse bridge status, tokens and recent video jobs", body = MuseBridgeInfo),
    ),
    tag = "Muse video"
)]
pub(crate) async fn info_handler(
    State(s): State<MuseState>,
) -> Result<Json<MuseBridgeInfo>, ProxyError> {
    Ok(Json(info(&s)?))
}

#[utoipa::path(
    post,
    path = "/admin/bridge/muse-web/tokens/rotate",
    responses(
        (status = 200, description = "New tokens; the connected extension is dropped", body = MuseBridgeInfo),
    ),
    tag = "Muse video"
)]
pub(crate) async fn rotate_tokens_handler(
    State(s): State<MuseState>,
) -> Result<Json<MuseBridgeInfo>, ProxyError> {
    s.settings.rotate_tokens()?;
    s.hub.disconnect_current();
    Ok(Json(info(&s)?))
}

#[utoipa::path(
    put,
    path = "/admin/bridge/muse-web/settings",
    request_body = MuseBridgeSettingsRequest,
    responses(
        (status = 200, description = "Settings saved", body = MuseBridgeInfo),
        (status = 400, description = "Timeout out of range", body = proxy_admin_api::ErrorEnvelope),
    ),
    tag = "Muse video"
)]
pub(crate) async fn settings_handler(
    State(s): State<MuseState>,
    Json(req): Json<MuseBridgeSettingsRequest>,
) -> Result<Json<MuseBridgeInfo>, ProxyError> {
    s.settings.set_job_timeout_secs(req.job_timeout_secs)?;
    Ok(Json(info(&s)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_names() {
        assert!(is_video_file_name("20261214-093000-abcd1234.mp4"));
        assert!(is_video_file_name("20261214-093000-abcd1234.webm"));
        for bad in [
            "x.mp4",
            "..%2Fproxy.db",
            "../20261214-093000-abcd1234.mp4",
            "20261214-093000-abcd1234.json",
            "20261214-093000-abcd123g.mp4",
            "20261214-093000-abcd1234-x.mp4",
        ] {
            assert!(!is_video_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn tokens_compare_exactly() {
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abd", "abc"));
        assert!(!token_matches("", ""));
    }
}
