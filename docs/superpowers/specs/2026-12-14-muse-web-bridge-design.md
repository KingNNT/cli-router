# muse.ai video tool for Claude Desktop (MCP + Chrome extension bridge)

Date: 2026-12-14 · Status: draft for review

## Intent

The user works in **Claude Desktop** and wants Claude to make **videos with
muse.ai** — the muse.ai web app, used through the user's own signed-in
Chrome. Claude stays the assistant: it writes and refines video prompts and
calls a tool; muse.ai renders the video; the file lands on the user's disk.

This is "a second way to use Muse through the browser", next to the existing
`muse` provider (Meta Muse Code API key). Reference for how the muse.ai page
behaves: [www222fff/muse2api](https://github.com/www222fff/muse2api), reviewed
at `fb9f414` (2026-12-14) — it drives `https://muse.ai` in headless Chromium;
its `drivers/browser/dom.py` and the video parts of `drivers/browser/driver.py`
are the starting point for page knowledge.

## Goals

- Claude Desktop can call MCP tools served by cli-router to:
  - start a muse.ai video from a prompt (optional aspect ratio, duration,
    first-frame image), and
  - wait for / fetch the result: the video saved to a local folder, its path,
    a `http://127.0.0.1:8787/...` link, and muse.ai's reply text.
- The work happens in a muse.ai tab in the user's own Chrome, driven by a
  small MV3 extension that talks to cli-router.
- Long renders (minutes) do not break Claude Desktop's tool-call timeouts.
- Clear status: the web UI shows whether the extension is connected, the tab
  is ready and signed in, and recent video jobs.

## Non-goals

- Exposing muse.ai as a chat **model** behind `/v1/messages` or
  `/v1/chat/completions` (Claude stays the model). No tool-call emulation, no
  token accounting.
- Images (could reuse the pipeline later), editing existing videos, uploads
  other than one first-frame image.
- Headless browsers, cookie import, VM keep-alive (approach B).
- Calling muse.ai's internal network protocol directly (approach C — later;
  would replace the DOM layer inside the content script).
- Several muse.ai accounts or several bridges at once.

## Anti-goals

- Anything that disguises automation or dodges muse.ai limits: no spoofed
  User-Agent, no blocking of the page's analytics, no account pooling, no
  automatic retries that start a new generation (each one spends quota).
- A bridge or MCP endpoint that any web page can drive. Local endpoints are
  reachable from every site the user visits; both channels need a token.
- Silent failure: if Chrome/the tab is missing, signed out, out of quota or
  the page changed, the tool returns a clear error Claude can relay.

## Constraints

- Proxy runs in Docker behind Caddy (prod `127.0.0.1:8787`, dev `:8788`),
  same machine as Chrome and Claude Desktop. `/admin/*` has a loopback Host
  guard. The data dir `~/.local/share/cli-router` is bind-mounted at the same
  path, so files the proxy writes there are visible on the host at that path.
- Clean-architecture rings; config/settings in SQLite via admin API / web UI;
  migrations in `adapters/storage/schema.rs`.
- Dependency policy: axum's `ws` feature is needed; a full MCP SDK is not —
  the few JSON-RPC methods are written by hand.
- Claude Desktop runs local MCP servers over **stdio** from
  `claude_desktop_config.json`. To reach an HTTP MCP endpoint it uses the
  `mcp-remote` bridge (`npx -y mcp-remote <url> --header ...`), which needs
  Node on the host. *(design call; alternative below)*

## Approaches considered

| | How | Trade-offs |
|---|---|---|
| **A. Chrome extension bridge** (picked) | MV3 extension in the user's Chrome keeps a WebSocket to the proxy; its content script drives a muse.ai tab. | Real signed-in session, nothing new in the Docker image. Chrome must be open; DOM selectors break when muse.ai changes its UI. |
| B. Headless Chromium in the proxy | Proxy drives Chromium over CDP with imported cookies (muse2api). | No open Chrome, but heavy image, cookie rotation, VM keep-alive; more ToS exposure. |
| C. muse.ai internal protocol | Replay the page's network calls. | Best once known, unknown today. Later step. |

Front door, given A:

| | How | Trade-offs |
|---|---|---|
| **MCP tools for Claude Desktop** (picked) | Claude calls `muse_*` tools; muse.ai is a tool, Claude stays the model. | Fits "Claude makes videos". No chat-format translation needed. |
| muse.ai as a chat model | Claude Desktop pointed at cli-router as its model gateway. | Needs a gateway setting Claude Desktop rarely exposes; tool calling would be emulated; video can't come back through chat. |

The user picked A with MCP, and wants C considered later.

## Design

```
Claude Desktop ─stdio─ mcp-remote ─HTTP─▶ proxy /mcp ─▶ MuseVideoJobs ─▶ BridgeHub
                                                                          │ WebSocket
                                        Chrome extension service worker ◀─┘
                                               │ tabs.sendMessage
                                               ▼
                                 content script in https://muse.ai tab ─DOM─▶ muse.ai
```

### Proxy side

1. **`BridgeHub`** (adapters): at most one connected extension session; runs
   one job at a time (FIFO queue); correlates messages by job id; tracks tab
   state; a new valid connection replaces the old one.
2. **`MuseVideoJobs`** (application use cases + an in-memory job store,
   adapters): `start(prompt, aspect, duration, first_frame) -> job_id`,
   `get(job_id, wait_secs)`, `list(recent)`. Job states: `queued`, `running`
   (with a progress note from the page, e.g. "rendering"), `done`, `failed`.
   Jobs live in memory (lost on restart; the files stay). Finished videos are
   written to `~/.local/share/cli-router/muse-videos/<yyyymmdd-hhmmss>-<id>.mp4`
   (extension from the MIME type) plus a `.json` sidecar with the prompt and
   muse.ai's reply text.
3. **MCP endpoint** (frameworks): `POST /mcp`, MCP Streamable HTTP with plain
   JSON responses (no server-initiated streams). Methods: `initialize`,
   `notifications/initialized`, `tools/list`, `tools/call`, `ping`. Auth:
   `Authorization: Bearer <mcp token>`. Not under `/admin` (that guard is
   about Host only) but applies the same loopback Host check.
4. **Tools**:
   - `muse_generate_video {prompt, aspect_ratio?, duration_seconds?,
     first_frame?}` → starts a job, then waits up to ~45 s; returns
     either the finished result or `{job_id, status}` with an instruction to
     call `muse_get_video`.
   - `muse_get_video {job_id, wait_seconds? (≤ 50)}` → waits for completion
     up to `wait_seconds`; returns `{status, path, url, reply_text}` or the
     error.
   - `muse_list_videos {limit?}` → recent jobs and files.
   - `muse_bridge_status {}` → connected / tab state, so Claude can tell the
     user to open Chrome or sign in.
   The ≤ 50 s waits keep every tool call under typical client timeouts;
   Claude polls for longer renders (muse2api uses a 600 s video timeout).
   First frame: `first_frame` is either a path under
   `~/.local/share/cli-router/muse-inputs/` (the only host folder the
   container can read; the web page tells the user to drop images there) or
   an `https://` image URL the proxy downloads (≤ 10 MB, image MIME only).
   No extra bind mounts, no "allowed root" setting. *(builder-check call)*
5. **Video file serving**: `GET /muse-videos/{name}` (loopback Host guard)
   so the returned link opens in a browser.
6. **WebSocket endpoint**: `GET /bridge/muse-web/ws?token=…`, requires the
   bridge token and an `Origin` of `chrome-extension://…`.
7. **Admin/status**: `GET /admin/bridge/muse-web` → `{connected,
   extension_version, tab, current_job, queue_len, last_error}`;
   `POST /admin/bridge/muse-web/tokens/rotate`. Tokens (bridge, MCP) and the
   job timeout live in a **new table `muse_bridge (key TEXT PRIMARY KEY,
   value TEXT)`** (migration), not in `settings`: `DbConfigRepository::save`
   rewrites `settings` wholesale, and `Config` is returned by
   `GET /admin/config`. Tokens are created on first start and shown only by
   this endpoint; the timeout is edited on the Muse video web page only.
   *(builder-check call)*

### Extension (`apps/muse-bridge-extension/`, plain JS, load unpacked)

- **Service worker**: connects to the proxy URL from options (default
  `http://127.0.0.1:8787`) with the bridge token; reconnects with backoff;
  20 s heartbeat (keeps the MV3 worker alive while connected); forwards jobs
  to the content script; relays progress and results.
- **Content script** (`https://muse.ai/*`), all page knowledge in `dom.js`:
  1. open a fresh thread (`/thread/new` via the page's router, else navigate);
  2. if a first frame is given, attach it through the page's file input;
  3. fill the textarea through the native setter (so React sees it) with
     `Generate a video (aspect ratio …, N seconds long): <prompt>`, send;
  4. watch the last agent bubble and attachments; report progress text;
  5. **approval cards are denied** (the agent asking to publish/upload on
     the user's behalf);
  6. when a video attachment appears and has loaded, `fetch` its `src`
     (blob: or https) inside the page, and send the bytes to the worker in
     chunks (base64, ≤ 512 KB per frame) with MIME type and size;
  7. if the reply finished as text only, ask once in the same thread
     "Please attach the final video file here in the chat"; if still no
     video after a grace period (~90 s), fail with `no_video` and the reply
     text;
  8. detect signed-out pages and quota messages (muse2api's hint lists) and
     fail with `signed_out` / `quota`.
- **Dedicated tab.** The extension never touches the user's own muse.ai
  tabs. It creates its own tab in a separate unfocused window
  (`chrome.windows.create({focused: false})`), remembers its id in
  `chrome.storage.session`, and recreates it if closed. Because Chrome
  throttles timers in background/occluded pages, the content script reacts to
  page changes with a `MutationObserver` rather than polling timers, and the
  service worker drives timeouts. Rendering itself happens on muse.ai's
  servers; the page only has to receive updates. The manual acceptance test
  runs with that window behind others; if renders stall there, the fallback
  is to keep the window visible and say so in the setup steps.
  *(builder-check call)*
- **Options**: proxy URL, bridge token. **Popup**: status, current job.

### Wire protocol (JSON text frames)

Extension → proxy: `hello {version, tab}`, `status {tab}`,
`progress {job, note}`, `video_begin {job, mime, size}`,
`video_chunk {job, seq, data_b64}`, `video_end {job, reply_text}`,
`failed {job, code, message, reply_text?}`, `pong`.
Proxy → extension: `job {job, prompt, aspect_ratio?, duration_seconds?,
first_frame? {mime, data_b64}, timeout_ms}`, `cancel {job}`, `ping`.

`tab` ∈ `ready | loading | missing | signed_out`. Failure codes: `signed_out`,
`quota`, `no_video`, `page_changed`, `timeout`, `cancelled`, `internal`.

### Timeouts and cancellation

- Job timeout 15 min by default (setting). The timeout is soft while the
  page still shows the Stop button: it gets one extension of half the
  timeout.
- No automatic retries anywhere.
- Jobs are not cancelled when an MCP call returns (Claude polls). A
  `muse_cancel_video {job_id}` tool sends `cancel`; the content script
  presses Stop.

### Claude Desktop setup (documented in the web UI and README)

```json
{
  "mcpServers": {
    "muse": {
      "command": "npx",
      "args": ["-y", "mcp-remote", "http://127.0.0.1:8787/mcp",
               "--header", "Authorization: Bearer <mcp token>"]
    }
  }
}
```

The web UI's "Muse video" page shows this snippet with the real token, the
bridge token for the extension, the connection status, recent jobs with
links, and the setup steps (load the unpacked extension, paste URL + token,
keep a muse.ai tab signed in).

## Security

- Both tokens are compared in constant time; rotating one drops the current
  session.
- `/mcp`, `/bridge/...`, `/muse-videos/...` all keep the loopback Host check;
  `/bridge` also checks the `chrome-extension://` Origin.
- A first-frame path is canonicalised and must sit under `muse-inputs/`;
  URLs must be `https`, are size-capped and MIME-checked.
- Prompts are kept only in the job sidecar files, not in the request log.

## Testing

- Rust: `BridgeHub` and `MuseVideoJobs` unit tests with a fake session
  (queueing, chunk reassembly, size limit, cancel, replacement, timeouts,
  soft-timeout extension); MCP endpoint tests (initialize/tools list/call,
  auth failures, wait-then-return-job-id); WebSocket integration test with a
  scripted fake extension producing a small fake MP4; token/Origin
  rejection; first-frame path/URL checks and file serving; tokens survive a
  config save.
- Extension: pure helpers in `dom.js` (state detection, progress parsing,
  hint matching, chunking) unit-tested with bun + happy-dom against saved
  HTML fixtures.
- Web UI: Muse video page tests with the fake fetch.
- Manual acceptance before merge: from Claude Desktop, ask for a short video;
  it renders in the muse.ai tab and the file opens from the returned path.

## Left to the builder

- Exact DOM selectors and readiness checks on the live page (start from
  muse2api; it may be stale).
- Chunk size, backoff numbers, poll intervals, grace periods.
- Job retention (how many finished jobs to keep in memory).
- Whether the MCP handler lives in a `frameworks::mcp` module or next to the
  other handlers.

## Later

- Approach C inside the content script (same bridge protocol).
- Images through the same pipeline (`muse_generate_image`).
- A stdio MCP shim shipped with cli-router so Node/`mcp-remote` isn't needed.
