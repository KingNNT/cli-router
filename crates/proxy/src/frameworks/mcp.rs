//! MCP endpoint (`POST /mcp`, Streamable HTTP with plain JSON responses)
//! serving the muse.ai video tools to Claude Desktop (through `mcp-remote`).

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::application::errors::ProxyError;
use crate::application::use_cases::{JobState, JobView, StartVideo};
use crate::frameworks::muse_bridge::{MuseState, status_dto, token_matches};

const PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_GET_WAIT_SECS: u64 = 50;

pub async fn mcp_handler(State(s): State<MuseState>, headers: HeaderMap, body: Bytes) -> Response {
    let expected = match s.settings.mcp_token() {
        Ok(t) => t,
        Err(e) => return e.into_response(),
    };
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !token_matches(given.trim(), &expected) {
        return (StatusCode::UNAUTHORIZED, "bad MCP token").into_response();
    }

    let msg: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return rpc_error(Value::Null, -32700, &format!("parse error: {e}")),
    };
    if msg.is_array() {
        return rpc_error(Value::Null, -32600, "batches are not supported");
    }
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A response or something else we did not ask for.
        return StatusCode::ACCEPTED.into_response();
    };
    let Some(id) = msg.get("id").cloned() else {
        // Notifications (e.g. notifications/initialized) need no answer.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("127.0.0.1:8787")
        .to_string();

    match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| SUPPORTED_VERSIONS.contains(v))
                .unwrap_or(PROTOCOL_VERSION);
            let mut resp = rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "cli-router-muse", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Make videos with muse.ai in the user's Chrome. muse_generate_video waits about 45 seconds; if the video is not ready, keep calling muse_get_video with the job_id until it is done or failed.",
                }),
            );
            if let Ok(v) = HeaderValue::from_str(&uuid::Uuid::new_v4().to_string()) {
                resp.headers_mut().insert("mcp-session-id", v);
            }
            resp
        }
        "ping" => rpc_result(id, json!({})),
        "tools/list" => rpc_result(id, json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return rpc_error(id, -32602, "tools/call needs a tool name");
            };
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call_tool(&s, name, args, &host).await {
                Ok(result) => rpc_result(id, result),
                Err(ToolCallError::Params(m)) => rpc_error(id, -32602, &m),
            }
        }
        _ => rpc_error(id, -32601, &format!("method not found: {method}")),
    }
}

fn rpc_result(id: Value, result: Value) -> Response {
    axum::Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response()
}

fn rpc_error(id: Value, code: i64, message: &str) -> Response {
    axum::Json(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    }))
    .into_response()
}

enum ToolCallError {
    Params(String),
}

fn args<T: for<'de> Deserialize<'de>>(v: Value) -> Result<T, ToolCallError> {
    serde_json::from_value(v).map_err(|e| ToolCallError::Params(format!("invalid arguments: {e}")))
}

#[derive(Deserialize)]
struct GenerateArgs {
    prompt: String,
    #[serde(default)]
    aspect_ratio: Option<String>,
    #[serde(default)]
    duration_seconds: Option<u32>,
    #[serde(default)]
    first_frame: Option<String>,
}

#[derive(Deserialize)]
struct GetArgs {
    job_id: String,
    #[serde(default)]
    wait_seconds: Option<u64>,
}

#[derive(Deserialize)]
struct ListArgs {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct CancelArgs {
    job_id: String,
}

async fn call_tool(
    s: &MuseState,
    name: &str,
    arguments: Value,
    host: &str,
) -> Result<Value, ToolCallError> {
    let out = match name {
        "muse_generate_video" => {
            let a: GenerateArgs = args(arguments)?;
            // One budget for the whole call (first-frame download included),
            // so it stays under the MCP client's request timeout.
            let began = std::time::Instant::now();
            let started = s
                .jobs
                .start(StartVideo {
                    prompt: a.prompt,
                    aspect_ratio: a.aspect_ratio,
                    duration_seconds: a.duration_seconds,
                    first_frame: a.first_frame,
                })
                .await;
            match started {
                Ok(job) => {
                    let wait = s.generate_wait.saturating_sub(began.elapsed());
                    job_result(s.jobs.wait(&job.job_id, wait).await, host)
                }
                Err(e) => tool_error(&e),
            }
        }
        "muse_get_video" => {
            let a: GetArgs = args(arguments)?;
            let wait = a
                .wait_seconds
                .unwrap_or(MAX_GET_WAIT_SECS)
                .min(MAX_GET_WAIT_SECS);
            job_result(
                s.jobs.wait(&a.job_id, Duration::from_secs(wait)).await,
                host,
            )
        }
        "muse_list_videos" => {
            let a: ListArgs = args(arguments)?;
            let jobs = s.jobs.list(a.limit.unwrap_or(10).clamp(1, 50));
            let lines: Vec<String> = jobs.iter().map(|j| one_line(j, host)).collect();
            let text = if lines.is_empty() {
                "No muse.ai videos since cli-router started.".to_string()
            } else {
                lines.join("\n")
            };
            let items: Vec<Value> = jobs.iter().map(|j| job_json(j, host)).collect();
            tool_ok(text, json!({ "videos": items }))
        }
        "muse_cancel_video" => {
            let a: CancelArgs = args(arguments)?;
            match s.jobs.cancel(&a.job_id) {
                Ok(job) => tool_ok(
                    format!("Cancelling job {}.", job.job_id),
                    job_json(&job, host),
                ),
                Err(e) => tool_error(&e),
            }
        }
        "muse_bridge_status" => {
            let st = status_dto(s.jobs.bridge_status());
            let text = if !st.connected {
                guidance("bridge_unavailable").to_string()
            } else {
                match st.tab.as_deref() {
                    Some("signed_out") => guidance("signed_out").to_string(),
                    Some(tab) => format!(
                        "Chrome extension connected (tab {tab}){}.",
                        if st.busy {
                            format!(", rendering, {} waiting", st.queue_len)
                        } else {
                            String::new()
                        }
                    ),
                    None => "Chrome extension connected.".to_string(),
                }
            };
            tool_ok(text, serde_json::to_value(st).unwrap_or_default())
        }
        other => return Err(ToolCallError::Params(format!("unknown tool: {other}"))),
    };
    Ok(out)
}

fn tool_ok(text: String, structured: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }],
        "structuredContent": structured,
        "isError": false,
    })
}

fn tool_error(e: &ProxyError) -> Value {
    let text = match e {
        ProxyError::BadRequest(m) => m.clone(),
        other => other.to_string(),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": true })
}

fn video_url(view: &JobView, host: &str) -> Option<String> {
    view.file_name
        .as_ref()
        .map(|f| format!("http://{host}/muse-videos/{f}"))
}

fn job_json(view: &JobView, host: &str) -> Value {
    let mut v = serde_json::to_value(view).unwrap_or_default();
    if let Some(obj) = v.as_object_mut() {
        obj.insert("url".into(), json!(video_url(view, host)));
    }
    v
}

fn one_line(j: &JobView, host: &str) -> String {
    let state = match j.state {
        JobState::Done => video_url(j, host).unwrap_or_default(),
        JobState::Failed => format!("failed ({})", j.error_code.as_deref().unwrap_or("unknown")),
        JobState::Running => "rendering".into(),
        JobState::Queued => "queued".into(),
    };
    let prompt: String = j.prompt.chars().take(60).collect();
    format!("{} · {} · {}", j.job_id, prompt, state)
}

/// What the user should do about a failure code.
fn guidance(code: &str) -> &'static str {
    match code {
        "bridge_unavailable" | "bridge_disconnected" => {
            "The cli-router Muse Chrome extension is not connected. Open Chrome with the extension installed and signed in to muse.ai, then try again."
        }
        "bridge_replaced" => "Another Chrome extension session connected and took over. Try again.",
        "signed_out" => "muse.ai is signed out. Sign in to muse.ai in Chrome, then try again.",
        "quota" => "muse.ai's usage limit is reached. Try again later.",
        "no_video" => "muse.ai answered without a video file.",
        "page_changed" => "The muse.ai page changed and the extension could not drive it.",
        "timeout" => "muse.ai did not deliver a video in time.",
        "cancelled" => "The video was cancelled.",
        _ => "The video could not be made.",
    }
}

fn job_result(view: Result<JobView, ProxyError>, host: &str) -> Value {
    let view = match view {
        Ok(v) => v,
        Err(e) => return tool_error(&e),
    };
    let structured = job_json(&view, host);
    match view.state {
        JobState::Done => {
            let mut text = format!(
                "Video ready: {}\nOpen: {}",
                view.path.as_deref().unwrap_or(""),
                video_url(&view, host).unwrap_or_default()
            );
            if let Some(reply) = view.reply_text.as_deref().filter(|r| !r.trim().is_empty()) {
                text.push_str(&format!("\nmuse.ai said: {reply}"));
            }
            tool_ok(text, structured)
        }
        JobState::Failed => {
            let code = view.error_code.as_deref().unwrap_or("internal");
            let mut text = format!(
                "{} ({code}: {})",
                guidance(code),
                view.error.as_deref().unwrap_or("")
            );
            if let Some(reply) = view.reply_text.as_deref().filter(|r| !r.trim().is_empty()) {
                text.push_str(&format!("\nmuse.ai said: {reply}"));
            }
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": structured,
                "isError": true,
            })
        }
        JobState::Running | JobState::Queued => {
            let note = view.progress.as_deref().unwrap_or(match view.state {
                JobState::Queued => "queued",
                _ => "rendering",
            });
            tool_ok(
                format!(
                    "Still rendering (job {id}, {note}). Call muse_get_video with job_id \"{id}\" to keep waiting.",
                    id = view.job_id
                ),
                structured,
            )
        }
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "muse_generate_video",
            "title": "Generate a video with muse.ai",
            "description": "Make a video with muse.ai in the user's signed-in Chrome. Waits about 45 seconds; returns the saved file path and a link when done, otherwise a job_id to pass to muse_get_video. Each call starts a new render and spends muse.ai quota, so do not call it again to retry a running job.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": "What the video should show: subject, action, setting, camera, style." },
                    "aspect_ratio": { "type": "string", "description": "Frame shape such as 16:9, 9:16 or 1:1." },
                    "duration_seconds": { "type": "integer", "minimum": 1, "maximum": 60, "description": "Desired length in seconds." },
                    "first_frame": { "type": "string", "description": "Optional starting image: a file name in the cli-router muse-inputs folder, or an https image URL." }
                },
                "required": ["prompt"]
            }
        },
        {
            "name": "muse_get_video",
            "title": "Wait for a muse.ai video",
            "description": "Wait for a video started by muse_generate_video. Returns the file path and link when done, the error when it failed, or the current progress after wait_seconds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "job_id": { "type": "string" },
                    "wait_seconds": { "type": "integer", "minimum": 0, "maximum": 50, "description": "How long to wait (default 50)." }
                },
                "required": ["job_id"]
            }
        },
        {
            "name": "muse_list_videos",
            "title": "List recent muse.ai videos",
            "description": "Recent muse.ai video jobs since cli-router started, newest first, with their files.",
            "inputSchema": {
                "type": "object",
                "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 50 } }
            }
        },
        {
            "name": "muse_cancel_video",
            "title": "Cancel a muse.ai video",
            "description": "Stop a queued or rendering video.",
            "inputSchema": {
                "type": "object",
                "properties": { "job_id": { "type": "string" } },
                "required": ["job_id"]
            }
        },
        {
            "name": "muse_bridge_status",
            "title": "muse.ai bridge status",
            "description": "Whether the Chrome extension is connected and its muse.ai tab is ready and signed in.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}
