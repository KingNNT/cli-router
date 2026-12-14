//! muse.ai bridge over real sockets: the extension WebSocket (a scripted fake
//! extension), the admin endpoints, video files, and the MCP endpoint.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use proxy::adapters::bridge::BridgeHub;
use proxy::adapters::storage::{FsVideoFiles, SqliteMuseBridgeStore, ensure_current};
use proxy::application::ports::{MuseBridgeSettings, VideoFiles};
use proxy::application::use_cases::MuseVideoJobs;
use proxy::frameworks::{MuseState, build_muse_router};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

struct App {
    base: String,
    addr: std::net::SocketAddr,
    dir: PathBuf,
    bridge_token: String,
    mcp_token: String,
}

async fn start(generate_wait: Duration) -> App {
    let dir = std::env::temp_dir().join(format!("muse-api-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let conn = rusqlite::Connection::open(dir.join("proxy.db")).unwrap();
    ensure_current(&conn).unwrap();
    let settings: Arc<dyn MuseBridgeSettings> = Arc::new(SqliteMuseBridgeStore::new(conn));
    let files: Arc<dyn VideoFiles> = Arc::new(FsVideoFiles::new(dir.clone()).unwrap());
    let hub = Arc::new(BridgeHub::new());
    let state = MuseState {
        hub: hub.clone(),
        jobs: Arc::new(MuseVideoJobs::new(
            hub,
            files,
            settings.clone(),
            reqwest::Client::new(),
            50,
        )),
        settings: settings.clone(),
        generate_wait,
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, build_muse_router(state))
            .await
            .unwrap();
    });
    App {
        base: format!("http://{addr}"),
        addr,
        dir,
        bridge_token: settings.bridge_token().unwrap(),
        mcp_token: settings.mcp_token().unwrap(),
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn ws_connect(app: &App, token: &str, origin: &str) -> Result<Ws, u16> {
    let mut req = format!("ws://{}/bridge/muse-web/ws?token={token}", app.addr)
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("origin", origin.parse().unwrap());
    match tokio_tungstenite::connect_async(req).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => Err(resp.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

async fn extension(app: &App) -> Ws {
    let mut ws = ws_connect(app, &app.bridge_token, "chrome-extension://abc")
        .await
        .unwrap();
    send(
        &mut ws,
        json!({"type":"hello","version":"0.1.0","tab":"ready"}),
    )
    .await;
    // Let the server register the session.
    for _ in 0..50 {
        if info(app).await["status"]["connected"] == true {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ws
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string())).await.unwrap();
}

/// Next non-ping frame from the proxy.
async fn recv(ws: &mut Ws) -> Option<Value> {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .ok()??;
        match msg {
            Ok(Message::Text(t)) => {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] != "ping" {
                    return Some(v);
                }
            }
            Ok(Message::Close(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Answer the next job with a 3-byte "video" after `delay`.
async fn serve_one_video(ws: &mut Ws, delay: Duration) {
    let job = recv(ws).await.expect("job frame");
    assert_eq!(job["type"], "job");
    let id = job["job"].as_str().unwrap().to_string();
    send(ws, json!({"type":"progress","job":id,"note":"rendering"})).await;
    tokio::time::sleep(delay).await;
    send(
        ws,
        json!({"type":"video_begin","job":id,"mime":"video/mp4","size":3}),
    )
    .await;
    send(
        ws,
        json!({"type":"video_chunk","job":id,"seq":0,"data_b64":"AQID"}),
    )
    .await;
    send(
        ws,
        json!({"type":"video_end","job":id,"reply_text":"Here is your video"}),
    )
    .await;
}

async fn info(app: &App) -> Value {
    reqwest::get(format!("{}/admin/bridge/muse-web", app.base))
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}

async fn mcp(app: &App, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{}/mcp", app.base))
        .bearer_auth(&app.mcp_token)
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn call(app: &App, tool: &str, args: Value) -> Value {
    let resp = mcp(
        app,
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":tool,"arguments":args}}),
    )
    .await;
    let v: Value = resp.json().await.unwrap();
    v["result"].clone()
}

// ── WebSocket ──────────────────────────────────────────────────────────

#[tokio::test]
async fn ws_rejects_wrong_token() {
    let app = start(Duration::from_secs(1)).await;
    assert_eq!(
        ws_connect(&app, "nope", "chrome-extension://abc")
            .await
            .err(),
        Some(401)
    );
}

#[tokio::test]
async fn ws_rejects_non_extension_origin() {
    let app = start(Duration::from_secs(1)).await;
    assert_eq!(
        ws_connect(&app, &app.bridge_token, "https://evil.example")
            .await
            .err(),
        Some(403)
    );
}

#[tokio::test]
async fn ws_hello_marks_bridge_connected() {
    let app = start(Duration::from_secs(1)).await;
    assert_eq!(info(&app).await["status"]["connected"], false);
    let _ws = extension(&app).await;
    let st = info(&app).await["status"].clone();
    assert_eq!(st["connected"], true);
    assert_eq!(st["tab"], "ready");
    assert_eq!(st["extension_version"], "0.1.0");
}

#[tokio::test]
async fn rotate_tokens_disconnects_the_extension() {
    let app = start(Duration::from_secs(1)).await;
    let mut ws = extension(&app).await;
    let rotated: Value = reqwest::Client::new()
        .post(format!("{}/admin/bridge/muse-web/tokens/rotate", app.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(rotated["bridge_token"], app.bridge_token.as_str());
    assert_ne!(rotated["mcp_token"], app.mcp_token.as_str());
    assert!(recv(&mut ws).await.is_none(), "socket closed");
    assert_eq!(info(&app).await["status"]["connected"], false);
    // The old token no longer works.
    assert_eq!(
        ws_connect(&app, &app.bridge_token, "chrome-extension://abc")
            .await
            .err(),
        Some(401)
    );
}

#[tokio::test]
async fn settings_put_validates_timeout() {
    let app = start(Duration::from_secs(1)).await;
    let client = reqwest::Client::new();
    let url = format!("{}/admin/bridge/muse-web/settings", app.base);
    let bad = client
        .put(&url)
        .json(&json!({"job_timeout_secs": 5}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    let ok: Value = client
        .put(&url)
        .json(&json!({"job_timeout_secs": 600}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ok["job_timeout_secs"], 600);
}

#[tokio::test]
async fn admin_rejects_foreign_host() {
    let app = start(Duration::from_secs(1)).await;
    let client = reqwest::Client::new();
    for path in ["/admin/bridge/muse-web", "/mcp", "/muse-videos/x.mp4"] {
        let resp = client
            .get(format!("{}{path}", app.base))
            .header("host", "evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 403, "{path}");
    }
}

// ── Video files ────────────────────────────────────────────────────────

#[tokio::test]
async fn video_route_serves_saved_file() {
    let app = start(Duration::from_secs(1)).await;
    std::fs::write(
        app.dir.join("muse-videos/20261214-093000-abcd1234.mp4"),
        b"\x01\x02\x03",
    )
    .unwrap();
    let resp = reqwest::get(format!(
        "{}/muse-videos/20261214-093000-abcd1234.mp4",
        app.base
    ))
    .await
    .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "video/mp4");
    assert_eq!(resp.bytes().await.unwrap().as_ref(), b"\x01\x02\x03");
}

#[tokio::test]
async fn video_route_rejects_traversal() {
    let app = start(Duration::from_secs(1)).await;
    for name in [
        "..%2Fproxy.db",
        "x.mp4",
        "20261214-093000-abcd1234.json",
        "20261214-093000-00000000.mp4",
    ] {
        let resp = reqwest::get(format!("{}/muse-videos/{name}", app.base))
            .await
            .unwrap();
        assert_eq!(resp.status(), 404, "{name}");
    }
}

// ── MCP ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn initialize_returns_capabilities_and_session_header() {
    let app = start(Duration::from_secs(1)).await;
    let resp = mcp(
        &app,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}),
    )
    .await;
    assert!(resp.headers().contains_key("mcp-session-id"));
    let v: Value = resp.json().await.unwrap();
    assert_eq!(v["id"], 1);
    assert_eq!(v["result"]["protocolVersion"], "2025-03-26");
    assert!(v["result"]["capabilities"]["tools"].is_object());
    assert_eq!(v["result"]["serverInfo"]["name"], "cli-router-muse");
}

#[tokio::test]
async fn requires_bearer_token() {
    let app = start(Duration::from_secs(1)).await;
    let resp = reqwest::Client::new()
        .post(format!("{}/mcp", app.base))
        .bearer_auth("wrong")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":"ping"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);
}

#[tokio::test]
async fn notification_is_accepted_with_202() {
    let app = start(Duration::from_secs(1)).await;
    let resp = mcp(
        &app,
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )
    .await;
    assert_eq!(resp.status(), 202);
    assert!(resp.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn unknown_method_and_get_are_rejected() {
    let app = start(Duration::from_secs(1)).await;
    let v: Value = mcp(
        &app,
        json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(v["error"]["code"], -32601);
    let get = reqwest::get(format!("{}/mcp", app.base)).await.unwrap();
    assert_eq!(get.status(), 405);
}

#[tokio::test]
async fn tools_list_has_five_tools_with_schemas() {
    let app = start(Duration::from_secs(1)).await;
    let v: Value = mcp(&app, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
        .await
        .json()
        .await
        .unwrap();
    let tools = v["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "muse_generate_video",
            "muse_get_video",
            "muse_list_videos",
            "muse_cancel_video",
            "muse_bridge_status"
        ]
    );
    for t in tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
    }
}

#[tokio::test]
async fn generate_video_returns_path_when_done_within_wait() {
    let app = start(Duration::from_secs(5)).await;
    let mut ws = extension(&app).await;
    let ext = tokio::spawn(async move {
        serve_one_video(&mut ws, Duration::ZERO).await;
        ws
    });
    let result = call(
        &app,
        "muse_generate_video",
        json!({"prompt":"a cat surfing","aspect_ratio":"9:16"}),
    )
    .await;
    let _ws = ext.await.unwrap();
    assert_eq!(result["isError"], false, "{result}");
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Video ready: "), "{text}");
    assert!(
        text.contains(&format!("http://{}/muse-videos/", app.addr)),
        "{text}"
    );
    assert!(text.contains("muse.ai said: Here is your video"), "{text}");
    let path = result["structuredContent"]["path"].as_str().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"\x01\x02\x03");
    // The link serves the same bytes.
    let url = result["structuredContent"]["url"].as_str().unwrap();
    assert_eq!(
        reqwest::get(url)
            .await
            .unwrap()
            .bytes()
            .await
            .unwrap()
            .as_ref(),
        b"\x01\x02\x03"
    );
}

#[tokio::test]
async fn generate_video_returns_job_id_when_still_running() {
    let app = start(Duration::from_millis(200)).await;
    let mut ws = extension(&app).await;
    let ext = tokio::spawn(async move {
        serve_one_video(&mut ws, Duration::from_millis(800)).await;
        ws
    });
    let result = call(&app, "muse_generate_video", json!({"prompt":"a cat"})).await;
    assert_eq!(result["isError"], false);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("Still rendering"), "{text}");
    assert!(text.contains("muse_get_video"), "{text}");
    let job_id = result["structuredContent"]["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ws = ext.await.unwrap();
    let done = call(
        &app,
        "muse_get_video",
        json!({"job_id": job_id, "wait_seconds": 5}),
    )
    .await;
    assert_eq!(done["structuredContent"]["state"], "done", "{done}");
    let listed = call(&app, "muse_list_videos", json!({})).await;
    assert_eq!(
        listed["structuredContent"]["videos"][0]["job_id"],
        job_id.as_str()
    );
}

#[tokio::test]
async fn get_unknown_job_is_a_tool_error() {
    let app = start(Duration::from_secs(1)).await;
    let result = call(
        &app,
        "muse_get_video",
        json!({"job_id":"nope","wait_seconds":0}),
    )
    .await;
    assert_eq!(result["isError"], true);
    assert!(
        result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("unknown job")
    );
}

#[tokio::test]
async fn bad_arguments_are_invalid_params() {
    let app = start(Duration::from_secs(1)).await;
    let v: Value = mcp(
        &app,
        json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"muse_get_video","arguments":{}}}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(v["error"]["code"], -32602);
}

#[tokio::test]
async fn bridge_unavailable_is_a_tool_error_with_guidance() {
    let app = start(Duration::from_secs(5)).await;
    let result = call(&app, "muse_generate_video", json!({"prompt":"a cat"})).await;
    assert_eq!(result["isError"], true);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Open Chrome"), "{text}");
    assert!(text.contains("bridge_unavailable"), "{text}");
    let status = call(&app, "muse_bridge_status", json!({})).await;
    assert_eq!(status["structuredContent"]["connected"], false);
}
