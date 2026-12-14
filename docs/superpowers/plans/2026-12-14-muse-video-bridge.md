# muse.ai Video Tool (MCP + Chrome Bridge) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Claude Desktop calls MCP tools on cli-router to make videos with muse.ai, rendered in a dedicated tab of the user's own Chrome via an MV3 extension, saved to `~/.local/share/cli-router/muse-videos/`.

**Architecture:** The proxy gains a `BridgeHub` adapter that holds one WebSocket session with the extension and runs one render at a time, a `MuseVideoJobs` use case (in-memory jobs, waits ≤ 50 s per call, files via a port), a hand-written MCP JSON-RPC endpoint at `/mcp`, a file route, and admin endpoints. The extension (plain JS) keeps the WebSocket, owns a dedicated muse.ai tab, and its content script drives the page DOM and streams the finished video back in chunks.

**Tech Stack:** Rust (axum 0.7 + `ws` feature, tokio, tokio-util `CancellationToken`, rusqlite, reqwest, base64, serde), plain JS MV3 extension tested with `bun test` + happy-dom, React web UI (existing stack).

**Spec:** `docs/superpowers/specs/2026-12-14-muse-web-bridge-design.md`

## Global Constraints

- Branch `feature/muse-video-bridge` off `develop`; conventional commits, no attribution lines.
- Rings: `domain ← application ← adapters ← frameworks`; only `main.rs` wires concrete types. Ports are `Arc<dyn Trait + Send + Sync>`.
- Errors use `ProxyError` (application); no `anyhow`.
- New Rust deps: axum feature `ws` (workspace `Cargo.toml`), dev-dep `tokio-tungstenite = "0.24"` (proxy). Nothing else.
- Loopback Host guard (`frameworks::host_guard::loopback_host_guard`) on every new route.
- No spoofed User-Agent, no analytics blocking, no automatic retry that starts a new render.
- MCP waits: `muse_generate_video` waits up to **45 s**; `muse_get_video` `wait_seconds` clamped to **0..=50** (default 50).
- Default job timeout **900 s** (15 min); soft extension: one extra **50 %** while the page reports `generating`.
- Video size cap **300 MB**; chunk ≤ **512 KiB** decoded; first-frame image ≤ **10 MB**, MIME `image/*`.
- Paths: videos `~/.local/share/cli-router/muse-videos/`, inputs `~/.local/share/cli-router/muse-inputs/` (derive from the data dir = parent of `proxy_db`).
- Video file name: `<YYYYMMDD-HHMMSS>-<job_id8>.<ext>` + sidecar `<same>.json`.
- Tokens: 32 random bytes, base64url without padding.

## Review Focus

1. Extension disconnects mid-render (Chrome closed / service worker restarts) → job fails `bridge_disconnected`, queue moves on, no hang (Task 3 test `disconnect_mid_job_fails_it_and_frees_the_queue`).
2. A second connection with the valid token while a job runs → old session closed, running job fails `bridge_replaced` (Task 3 test `new_session_replaces_old_and_fails_its_job`).
3. Path tricks in `first_frame` (`../`, symlink out of `muse-inputs`, absolute path elsewhere) and in `/muse-videos/{name}` (`..`, `/`) → rejected 400/404 (Task 4 tests `first_frame_rejects_paths_outside_inputs`, Task 5 test `video_route_rejects_traversal`).
4. `muse_get_video` with an unknown / expired job id → MCP tool result `isError: true` with "unknown job", not a JSON-RPC protocol error (Task 6 test `get_unknown_job_is_a_tool_error`).
5. Chunks out of order, missing, or past the size cap → job fails `internal` with a clear message, file not written (Task 3 test `bad_chunks_fail_the_job`).

---

### Task 1: Settings store for tokens and timeout (migration V19)

**Files:**
- Modify: `crates/proxy/src/adapters/storage/schema.rs` (add `(19, MIGRATION_V19)`)
- Create: `crates/proxy/src/adapters/storage/muse_bridge_store.rs`
- Modify: `crates/proxy/src/adapters/storage/mod.rs`
- Create: `crates/proxy/src/application/ports/muse_bridge.rs`, modify `ports/mod.rs`

**Interfaces:**
- Produces (port, `application::ports::muse_bridge`):
  ```rust
  pub trait MuseBridgeSettings: Send + Sync {
      fn bridge_token(&self) -> Result<String, ProxyError>;   // created on first call
      fn mcp_token(&self) -> Result<String, ProxyError>;      // created on first call
      fn rotate_tokens(&self) -> Result<(), ProxyError>;
      fn job_timeout_secs(&self) -> Result<u64, ProxyError>;  // default 900
      fn set_job_timeout_secs(&self, secs: u64) -> Result<(), ProxyError>; // 60..=7200 else BadRequest
  }
  ```
- Produces (adapter): `SqliteMuseBridgeStore::new(conn: Arc<Mutex<rusqlite::Connection>>)` implementing it. Table: `CREATE TABLE IF NOT EXISTS muse_bridge (key TEXT PRIMARY KEY, value TEXT NOT NULL)`; keys `bridge_token`, `mcp_token`, `job_timeout_secs`.

- [ ] **Step 1: Write failing tests** in `muse_bridge_store.rs`:
  - `tokens_are_created_once_and_stable` — two `bridge_token()` calls equal, length 43, differ from `mcp_token()`.
  - `rotate_changes_both_tokens`.
  - `timeout_defaults_to_900_and_validates` — default 900; `set(30)` → `BadRequest`; `set(600)` then get 600.
  - `tokens_survive_config_save` — open a temp DB with `ensure_current`, create tokens, run `DbConfigRepository::save` with a minimal config, tokens unchanged.
- [ ] **Step 2:** `cargo test -p proxy --lib muse_bridge_store` → FAIL (module missing).
- [ ] **Step 3:** Add migration V19 and implement the store (token = `base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand 32 bytes)`; use `uuid::Uuid::new_v4()` bytes ×2 as the random source to avoid a new dep). Also add a schema test row to the existing migration tests if they enumerate versions.
- [ ] **Step 4:** Tests pass; `cargo test -p proxy --lib schema` still passes.
- [ ] **Step 5:** Commit `feat(proxy): add muse bridge settings store`.

### Task 2: Bridge protocol types and video job ports

**Files:**
- Create: `crates/proxy/src/adapters/bridge/mod.rs`, `crates/proxy/src/adapters/bridge/protocol.rs`
- Modify: `crates/proxy/src/application/ports/muse_bridge.rs`, `crates/proxy/src/adapters/mod.rs`

**Interfaces:**
- Produces (ports, same file as Task 1):
  ```rust
  pub struct VideoSpec { pub prompt: String, pub aspect_ratio: Option<String>,
      pub duration_seconds: Option<u32>, pub first_frame: Option<InputImage>, pub timeout: Duration }
  pub struct InputImage { pub mime: String, pub bytes: Vec<u8> }
  pub struct RenderedVideo { pub mime: String, pub bytes: Vec<u8>, pub reply_text: String }
  pub struct RenderFailure { pub code: String, pub message: String, pub reply_text: Option<String> }
  pub enum TabState { Ready, Loading, Missing, SignedOut }        // serde snake_case
  pub struct BridgeStatus { pub connected: bool, pub extension_version: Option<String>,
      pub tab: Option<TabState>, pub busy: bool, pub queue_len: usize, pub last_error: Option<String> }
  #[async_trait] pub trait VideoBridge: Send + Sync {
      fn status(&self) -> BridgeStatus;
      async fn render(&self, spec: VideoSpec, progress: tokio::sync::mpsc::UnboundedSender<String>,
                      cancel: tokio_util::sync::CancellationToken) -> Result<RenderedVideo, RenderFailure>;
  }
  pub struct SavedVideo { pub path: PathBuf, pub file_name: String }
  pub trait VideoFiles: Send + Sync {
      fn save(&self, job_id: &str, created_at_ms: i64, video: &RenderedVideo, prompt: &str) -> Result<SavedVideo, ProxyError>;
      fn videos_dir(&self) -> PathBuf;
      fn inputs_dir(&self) -> PathBuf;
  }
  ```
- Produces (`adapters::bridge::protocol`): `#[serde(tag = "type", rename_all = "snake_case")] enum FromExtension { Hello{version, tab}, Status{tab}, Progress{job, note}, VideoBegin{job, mime, size}, VideoChunk{job, seq, data_b64}, VideoEnd{job, reply_text}, Failed{job, code, message, reply_text}, Pong }` and `enum ToExtension { Job{job, prompt, aspect_ratio, duration_seconds, first_frame: Option<FrameB64{mime, data_b64}>, timeout_ms}, Cancel{job}, Ping }`.

- [ ] **Step 1: Failing tests** in `protocol.rs`: `parses_each_extension_message` (one JSON literal per variant, exact field names from the spec's wire protocol), `job_serializes_with_snake_case_type` (`{"type":"job",...}`, `first_frame` omitted when `None`).
- [ ] **Step 2:** run → FAIL. **Step 3:** implement types. **Step 4:** pass.
- [ ] **Step 5:** Commit `feat(proxy): add muse bridge protocol and ports`.

### Task 3: `BridgeHub` adapter

**Files:**
- Create: `crates/proxy/src/adapters/bridge/hub.rs`

**Interfaces:**
- Consumes: Task 2 types.
- Produces:
  ```rust
  pub struct BridgeHub;  // Arc-shared, interior state behind std Mutex + tokio Mutex for the render slot
  impl BridgeHub {
      pub fn new() -> Self;
      /// Register a session; returns its id and the outbound frame receiver. Replaces any existing session.
      pub fn connect(&self, version: String, tab: TabState) -> (u64, tokio::sync::mpsc::UnboundedReceiver<ToExtension>);
      pub fn on_message(&self, session: u64, msg: FromExtension);
      pub fn disconnect(&self, session: u64);
  }
  impl VideoBridge for BridgeHub { ... }
  ```
- Behaviour: `render` errs `RenderFailure{code:"bridge_unavailable"}` immediately if no session; acquires the render slot (FIFO `tokio::sync::Mutex<()>`); sends `Job` (job id = uuid v4 simple); forwards `Progress` notes; reassembles chunks in `seq` order, verifying `size` and the 300 MB cap; resolves on `VideoEnd`; on `Failed` returns its code/message/reply_text; on timeout: if last `Status`/`Progress` shows generating once, extend by 50 % once, else send `Cancel` and fail `timeout`; on `cancel` token: send `Cancel`, fail `cancelled`; on session replaced/disconnected: fail `bridge_replaced` / `bridge_disconnected`. Heartbeat (`Ping` every 20 s) is sent by the WS handler (Task 5), not the hub.

- [ ] **Step 1: Failing tests** (tokio, a fake session driven through `connect`/`on_message`, `tokio::time::pause()` for timeouts):
  - `render_without_session_is_bridge_unavailable`
  - `render_reassembles_chunks_and_returns_video` (2 chunks, `size` matches, `reply_text` kept)
  - `progress_notes_are_forwarded`
  - `jobs_run_one_at_a_time_in_order` (second render's `Job` frame only after first `VideoEnd`)
  - `failed_message_maps_to_render_failure` (`quota`)
  - `timeout_sends_cancel_and_fails` and `timeout_extends_once_while_generating`
  - `cancel_token_sends_cancel`
  - `disconnect_mid_job_fails_it_and_frees_the_queue` (Review Focus 1)
  - `new_session_replaces_old_and_fails_its_job` (Review Focus 2)
  - `bad_chunks_fail_the_job` (gap in `seq`, size mismatch, over cap) (Review Focus 5)
  - `status_reports_tab_and_queue`
- [ ] **Step 2:** run → FAIL. **Step 3:** implement. **Step 4:** pass, plus `cargo clippy -p proxy -- -D warnings`.
- [ ] **Step 5:** Commit `feat(proxy): add muse bridge hub`.

### Task 4: Video files adapter, first-frame loading, `MuseVideoJobs` use case

**Files:**
- Create: `crates/proxy/src/adapters/storage/muse_videos.rs` (`FsVideoFiles::new(data_dir: PathBuf)`)
- Create: `crates/proxy/src/application/use_cases/muse_video.rs`
- Modify: `crates/proxy/src/application/use_cases/mod.rs`, `adapters/storage/mod.rs`

**Interfaces:**
- Consumes: `VideoBridge`, `VideoFiles`, `MuseBridgeSettings`.
- Produces:
  ```rust
  pub enum JobState { Queued, Running, Done, Failed }  // serde snake_case
  pub struct JobView { pub job_id: String, pub state: JobState, pub progress: Option<String>,
      pub prompt: String, pub created_at_ms: i64, pub path: Option<String>, pub file_name: Option<String>,
      pub reply_text: Option<String>, pub error_code: Option<String>, pub error: Option<String> }
  pub struct StartVideo { pub prompt: String, pub aspect_ratio: Option<String>,
      pub duration_seconds: Option<u32>, pub first_frame: Option<String> }  // path or https URL
  pub struct MuseVideoJobs;
  impl MuseVideoJobs {
      pub fn new(bridge: Arc<dyn VideoBridge>, files: Arc<dyn VideoFiles>,
                 settings: Arc<dyn MuseBridgeSettings>, http: reqwest::Client, retain: usize /* 50 */) -> Self;
      pub async fn start(&self, req: StartVideo) -> Result<JobView, ProxyError>; // validates, loads first frame, spawns render
      pub async fn wait(&self, job_id: &str, wait: Duration) -> Result<JobView, ProxyError>; // unknown id → NotFound-style BadRequest("unknown job")
      pub fn list(&self, limit: usize) -> Vec<JobView>;                           // newest first
      pub fn cancel(&self, job_id: &str) -> Result<JobView, ProxyError>;
      pub fn bridge_status(&self) -> BridgeStatus;
  }
  ```
- `start` validation: empty prompt → BadRequest; `aspect_ratio` must match `^\d{1,2}:\d{1,2}$`; `duration_seconds` 1..=60. First frame: `https://` → GET via `http` (≤ 10 MB, `content-type` `image/*`); else path canonicalised and must start with canonical `inputs_dir()`.
- Jobs: `HashMap<String, Job>` behind a Mutex; each job has a `tokio::sync::watch::Sender<JobView>`; `wait` awaits `changed()` until `Done|Failed` or the timeout. Keep the newest `retain` finished jobs.

- [ ] **Step 1: Failing tests** with a fake `VideoBridge` and `FsVideoFiles` on a `tempfile`-style dir under `std::env::temp_dir()`:
  - `start_then_wait_returns_saved_file` (file and `.json` sidecar exist; sidecar has `prompt`, `reply_text`)
  - `wait_returns_running_view_after_timeout` (fake bridge never finishes; `wait(…, 1s)` with paused time returns `Running`)
  - `render_failure_is_reported_on_the_job` (`quota` code + message)
  - `start_validates_prompt_aspect_and_duration`
  - `first_frame_rejects_paths_outside_inputs` (`../x.png`, absolute `/etc/hosts`, symlink pointing outside) (Review Focus 3)
  - `first_frame_loads_from_inputs_dir`
  - `list_is_newest_first_and_capped`
  - `cancel_fires_the_token`
  - `file_name_format` (`20261214-093000-abcd1234.mp4` from a fixed timestamp, ext from MIME `video/mp4`→`mp4`, `video/webm`→`webm`, other→`bin`)
- [ ] **Step 2:** FAIL. **Step 3:** implement. **Step 4:** pass.
- [ ] **Step 5:** Commit `feat(proxy): add muse video jobs`.

### Task 5: HTTP surface — WebSocket, file route, admin endpoints, DTOs

**Files:**
- Modify: `Cargo.toml` (workspace axum `features = ["ws"]`), `crates/proxy/Cargo.toml` (dev-dep `tokio-tungstenite`)
- Create: `crates/proxy/src/frameworks/muse_bridge.rs`
- Modify: `crates/proxy/src/frameworks/mod.rs`, `frameworks/server.rs` (merge `build_muse_router(state)`), `frameworks/openapi.rs`
- Modify: `crates/proxy-admin-api/src/lib.rs` (DTOs), `apps/web/openapi.json` (snapshot test regenerates it)
- Test: `crates/proxy/tests/muse_bridge_api.rs`

**Interfaces:**
- Produces:
  ```rust
  #[derive(Clone)] pub struct MuseState { pub hub: Arc<BridgeHub>, pub jobs: Arc<MuseVideoJobs>,
      pub settings: Arc<dyn MuseBridgeSettings>, pub files: Arc<dyn VideoFiles> }
  pub fn build_muse_router(state: MuseState) -> Router; // all routes behind loopback_host_guard
  ```
- Routes:
  - `GET /bridge/muse-web/ws?token=` — 401 if token wrong (constant-time compare: compare SHA-256 digests with `==` over fixed-length arrays), 403 if `Origin` missing or not `chrome-extension://…`. First frame must be `Hello` within 10 s. Pump: hub → socket; socket → `hub.on_message`; `Ping` every 20 s; close → `hub.disconnect`. axum `WebSocketUpgrade::max_message_size(2 * 1024 * 1024)`.
  - `GET /muse-videos/{name}` — `name` must match `^[0-9]{8}-[0-9]{6}-[0-9a-f]{8}\.(mp4|webm|bin)$`, else 404; streams the file with its content type.
  - `GET /admin/bridge/muse-web` → `MuseBridgeInfo { status: BridgeStatusDto, bridge_token, mcp_token, job_timeout_secs, videos_dir, inputs_dir, recent: Vec<MuseVideoJobDto> }`.
  - `POST /admin/bridge/muse-web/tokens/rotate` → `MuseBridgeInfo` (and drops the current session via `hub.disconnect`).
  - `PUT /admin/bridge/muse-web/settings` body `{ job_timeout_secs }` → `MuseBridgeInfo`.
  - `/admin/status` `StatusResponse` gains `muse_bridge_connected: bool` (serde default false).
- DTOs in `proxy-admin-api`: `MuseBridgeInfo`, `BridgeStatusDto`, `MuseVideoJobDto`, `MuseBridgeSettingsRequest` (utoipa `ToSchema`).

- [ ] **Step 1: Failing integration tests** (`tests/muse_bridge_api.rs`, start the app on an ephemeral port like `tests/common`, connect with `tokio-tungstenite`):
  - `ws_rejects_wrong_token` (401) and `ws_rejects_non_extension_origin` (403, `Origin: https://evil.example`)
  - `ws_hello_marks_bridge_connected` (`GET /admin/bridge/muse-web` → `connected: true`, `tab: "ready"`)
  - `admin_rejects_foreign_host` (`Host: evil.example` → 403 on `/admin/bridge/muse-web`, `/mcp`, `/muse-videos/x`)
  - `video_route_serves_saved_file` and `video_route_rejects_traversal` (`..%2Fproxy.db`, `x.mp4`) (Review Focus 3)
  - `rotate_tokens_disconnects_the_extension`
  - `settings_put_validates_timeout`
- [ ] **Step 2:** FAIL. **Step 3:** implement; update OpenAPI registration; run `cargo test -p proxy --test openapi_snapshot` to refresh `apps/web/openapi.json`.
- [ ] **Step 4:** pass; `cd apps/web && bun run check:api` (regenerate `src/api/schema.d.ts` with `bun run gen:api` if that script exists, else per `package.json`).
- [ ] **Step 5:** Commit `feat(proxy): expose the muse bridge websocket and admin endpoints`.

### Task 6: MCP endpoint and tools

**Files:**
- Create: `crates/proxy/src/frameworks/mcp.rs`
- Modify: `crates/proxy/src/frameworks/muse_bridge.rs` (route `POST /mcp`, `GET /mcp` → 405)
- Test: `crates/proxy/tests/muse_mcp.rs`

**Interfaces:**
- Consumes: `MuseState` (Task 5), `MuseVideoJobs` (Task 4).
- Produces: `async fn mcp_handler(State<MuseState>, HeaderMap, Json<serde_json::Value>) -> Response`.
- Protocol: JSON-RPC 2.0, protocol version `"2025-06-18"` (echo the client's if it sends `2025-03-26` or `2024-11-05`). `Authorization: Bearer <mcp_token>` required (401 otherwise). Notifications (no `id`) → `202 Accepted`, empty body. Batches → JSON-RPC error `-32600`. Responses `Content-Type: application/json`; `initialize` result: `{protocolVersion, capabilities: {tools: {}}, serverInfo: {name: "cli-router-muse", version: CARGO_PKG_VERSION}}`; set `Mcp-Session-Id` header to a uuid on initialize (accepted but not required later).
- Tools (`tools/list` with JSON Schemas; `tools/call` returns `{content: [{type:"text", text}], structuredContent, isError}`):
  - `muse_generate_video {prompt: string (required), aspect_ratio?: string, duration_seconds?: integer, first_frame?: string}` → start + wait 45 s.
  - `muse_get_video {job_id: string (required), wait_seconds?: integer 0..50}`.
  - `muse_list_videos {limit?: integer 1..50 (default 10)}`.
  - `muse_cancel_video {job_id: string}`.
  - `muse_bridge_status {}`.
  - Text content: done → `Video ready: <path>\nOpen: http://127.0.0.1:<port>/muse-videos/<file>\nmuse.ai said: <reply>`; running → `Still rendering (job <id>, <progress>). Call muse_get_video with job_id "<id>" to keep waiting.`; failure → `isError: true`, text names the code and what the user should do (`bridge_unavailable` → "Open Chrome with the cli-router Muse extension and a signed-in muse.ai tab", `signed_out` → "Sign in to muse.ai in Chrome", `quota` → "muse.ai usage limit reached"). The link port comes from the request `Host` header.
  - Tool-level errors (unknown job, validation) → `isError: true`; unknown tool / bad params shape → JSON-RPC `-32602`; unknown method → `-32601`.

- [ ] **Step 1: Failing tests** (in-process app + fake extension over WS that answers `Job` with a 3-byte "video"):
  - `initialize_returns_capabilities_and_session_header`
  - `requires_bearer_token` (401)
  - `notification_is_accepted_with_202`
  - `tools_list_has_five_tools_with_schemas`
  - `generate_video_returns_path_when_done_within_wait`
  - `generate_video_returns_job_id_when_still_running` (fake extension delays past a test-only wait override: `MuseVideoJobs` wait passed from `MuseState.generate_wait: Duration`, default 45 s, test 200 ms)
  - `get_unknown_job_is_a_tool_error` (Review Focus 4)
  - `bridge_unavailable_is_a_tool_error_with_guidance`
- [ ] **Step 2:** FAIL. **Step 3:** implement. **Step 4:** pass.
- [ ] **Step 5:** Commit `feat(proxy): serve muse video tools over mcp`.

### Task 7: Composition root

**Files:**
- Modify: `crates/proxy/src/main.rs`, `crates/proxy/src/lib.rs` (`serve` takes the extra state)

- [ ] **Step 1:** Wire `SqliteMuseBridgeStore` (on its own connection to `proxy.db`), `FsVideoFiles::new(data_dir)` (create both dirs at startup), `BridgeHub`, `MuseVideoJobs` (retain 50), `MuseState`, and `StatusResponse.muse_bridge_connected`.
- [ ] **Step 2:** `cargo build -p proxy && cargo test --workspace` → all pass; `cargo clippy --workspace --all-targets -- -D warnings` clean.
- [ ] **Step 3:** Smoke: `CLI_ROUTER_PORT=18999 ./target/debug/cli-router-proxy --db <scratch>/t.db`, then `curl -s -H 'Host: localhost' 127.0.0.1:18999/admin/bridge/muse-web` shows `connected: false` and two tokens; `curl` an MCP `initialize` with the token → 200.
- [ ] **Step 4:** Commit `feat(proxy): wire the muse video bridge`.

### Task 8: Chrome extension

**Files (all new, `apps/muse-bridge-extension/`):**
- `manifest.json` — MV3; `name: "cli-router Muse bridge"`; `permissions: ["storage", "tabs"]`; `host_permissions: ["https://muse.ai/*", "http://127.0.0.1/*", "http://localhost/*"]`; `background.service_worker: "sw.js"` (`type: "module"`); `content_scripts: [{matches: ["https://muse.ai/*"], js: ["dom.js", "content.js"], run_at: "document_idle"}]`; `options_page: "options.html"`; `action.default_popup: "popup.html"`.
- `sw.js` — connection (URL+token from `chrome.storage.local`; `ws(s)://<host>/bridge/muse-web/ws?token=`), backoff 1 s → 30 s, `pong` on `ping`, own 20 s keep-alive, dedicated tab/window management (`chrome.windows.create({url: "https://muse.ai/thread/new", focused: false})`, id in `chrome.storage.session`, recreate on close), job relay, tab state reporting.
- `content.js` — job runner: new thread, optional first-frame upload via `DataTransfer` on `input[type=file]`, fill + send, `MutationObserver` watching agent bubbles/attachments, deny approval cards, progress notes, ask-once for the file, 90 s grace, fetch media `src` → `Blob` → chunks (≤ 512 KiB) → base64 → messages to the worker; handles `cancel` (click Stop).
- `dom.js` — all selectors/hints (from muse2api `dom.py`: `textarea`, `div[class*="hatch-agent-bubble-bg"]`, `[data-testid^="hatch-chat-attachment-presentation-"]`, `button[aria-label*="Stop" i]`, `[data-testid="hatch-inline-approval-card"]`, `input[type="file"]`, login/quota hints) and pure helpers exported on `globalThis.MuseDom` **and** as ES exports for tests: `pageState(doc)`, `chatState(doc)`, `pickVideo(attachments)`, `matchesHint(text, hints)`, `videoPrompt({prompt, aspect_ratio, duration_seconds})` (→ `"Generate a video (aspect ratio 16:9, 8 seconds long): …"`), `chunk(bytes, size)`.
- `options.html/js`, `popup.html/js`, `package.json` (devDeps `happy-dom`), `tests/dom.test.js`, `tests/fixtures/*.html` (hand-written minimal pages: ready, signed-out, generating, done-with-video, approval-card).

- [ ] **Step 1: Failing tests** `bun test` in the extension dir: `pageState` (ready/missing input/signed out), `chatState` (generating via Stop button, approval detected, attachments listed), `pickVideo` prefers `video` with a non-empty src, `matchesHint` case-insensitive, `videoPrompt` exact strings (with/without hints), `chunk` sizes.
- [ ] **Step 2:** FAIL. **Step 3:** implement all files. **Step 4:** tests pass; `npx --yes web-ext lint`-style validation is optional — at minimum load unpacked in Chrome without manifest errors (manual, Task 10).
- [ ] **Step 5:** Commit `feat(muse-bridge): add the chrome extension`.

### Task 9: Web UI "Muse video" page

**Files:**
- Create: `apps/web/src/routes/muse.tsx`, `apps/web/src/routes/muse.test.tsx`
- Modify: `apps/web/src/router.tsx`, `apps/web/src/components/AppSidebar.tsx` (Configure group, label "Muse video", icon `Clapperboard`), `apps/web/src/api/queries.ts` (`useMuseBridge`, `useRotateMuseTokens`, `useUpdateMuseSettings`; poll every 5 s)

- [ ] **Step 1: Failing tests:** shows "Connected"/"Not connected" and tab state; shows the Claude Desktop JSON snippet containing `http://<window.location.host>/mcp` and the MCP token; copy buttons for both tokens; rotate asks for confirmation then calls `POST …/tokens/rotate`; timeout field saves via `PUT …/settings` and shows validation errors; recent jobs list with link `/muse-videos/<file>` and error codes; setup steps mention `apps/muse-bridge-extension` and `muse-inputs`.
- [ ] **Step 2:** FAIL. **Step 3:** implement with existing components (`PageHeader`, `SectionCard`, `CopyButton`, `ConfirmDialog`, `SaveBar` pattern). **Step 4:** `bun run typecheck && bun run lint && bun run test && bun run build` pass.
- [ ] **Step 5:** Commit `feat(web): add the muse video page`.

### Task 10: Docs and manual acceptance

**Files:**
- Modify: `CLAUDE.md` (proxy routes list, architecture tree entries for `adapters/bridge`, `frameworks/mcp.rs`, `apps/muse-bridge-extension`, design-doc list entry), `docs/specs/provider-config.md` only if it lists admin routes.

- [ ] **Step 1:** Update docs; commit `docs: document the muse video bridge`.
- [ ] **Step 2 (manual, with the user):** rebuild dev stack (`mise run local:docker:up`); load the unpacked extension; set URL `http://127.0.0.1:8788` + bridge token; sign in to muse.ai in that Chrome; add the MCP snippet to Claude Desktop; ask Claude for a short video; confirm the file opens from the returned path and the link. Repeat with the bridge window behind other windows. Fix selectors in `dom.js` as needed (commit `fix(muse-bridge): …`).
- [ ] **Step 3:** PR to `develop` with test plan; merge after the user confirms; `mise run prod:docker:up`.
