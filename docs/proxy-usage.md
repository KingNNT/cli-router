# Proxy Usage Guide

Complete guide to configuring and running the `llm-hub` proxy daemon.

## Quick Start

```bash
# First start: the database has no users, so name the first admin.
DATABASE_URL=postgres://llm_hub:<password>@127.0.0.1:5432/llm_hub \
LLM_HUB_MASTER_KEY=<your saved key> \
LLM_HUB_ADMIN_USERNAME=admin LLM_HUB_ADMIN_PASSWORD='<at least 8 chars>' \
cargo run -p hub
```

Sign in to the web UI (`/ui`) as that admin, add a credential and a model, then
create a virtual key on the **Keys** page. Clients send that key; the hub uses the
credential's own secret upstream:

```bash
ANTHROPIC_BASE_URL=http://127.0.0.1:8787 ANTHROPIC_API_KEY=sk-hub-... claude
```

A key may only call the models its `llm.invoke:<glob>` permissions match
(`llm.invoke:*` for all); other models get `403`. The admin variables are read only
while the database has no users.

The proxy accepts both **Anthropic** (`/v1/messages`) and **OpenAI** (`/v1/chat/completions`) request formats. Point any compatible tool at it — Claude Code, OpenCode, Cursor, etc.

---

## Configuration

Config is stored in the SQLite database (`~/.local/share/cli-router/proxy.db`) — the **single source of truth**. The proxy reads config from DB at startup, and the admin API reads/writes DB directly. All config changes happen via the admin API or TUI and take effect immediately (hot reload).

> **Config shape changed.** Config is now two lists, `credentials[]` and `models[]`
> (see [`docs/specs/provider-config.md`](specs/provider-config.md)). The `[[providers]]` /
> `[[routing]]` TOML examples below describe the legacy shape and are kept as a
> reference for what to put in each credential's `auth` and options; to configure the
> proxy today, create credentials and a model list through the web UI, TUI or admin API.

### Database:

```bash
# The hub stores everything in Postgres and needs both variables. Generate the
# master key once (`openssl rand -base64 32`) and keep it: credentials stored
# under one key cannot be read with another.
DATABASE_URL=postgres://llm_hub:<password>@127.0.0.1:5432/llm_hub \
LLM_HUB_MASTER_KEY=<your saved key> \
cargo run -p hub

# Move an old cli-router proxy.db (schema 18) into an empty database:
cargo run -p hub -- import-sqlite --proxy-db ~/.local/share/cli-router/proxy.db \
  --pricing-db ~/.local/share/cli-router/pricing.db
```

---

## Auth Types

### API Key (permanent, never expires)

```toml
[[providers]]
name = "anthropic"
kind = "anthropic"
auth = { type = "api_key", value = "sk-ant-your-key" }
```

Or use env var interpolation:

```toml
[[providers]]
name = "anthropic"
kind = "anthropic"
auth = { type = "api_key", value = "${ANTHROPIC_API_KEY}" }
```

### Bearer Token (manual, no auto-refresh)

If you have a long-lived token from `claude setup-token`:

```toml
[[providers]]
name = "anthropic"
kind = "anthropic"
auth = { type = "bearer", value = "sk-ant-oat-..." }
```

### Anthropic OAuth (auto-refresh)

Set up via the TUI (recommended) — see [OAuth Setup](#oauth-setup) below. The resulting config:

```toml
[[providers]]
name = "anthropic"
kind = "anthropic"
auth = { type = "anthropic_oauth", access_token = "sk-ant-oat-...", refresh_token = "sk-ant-oar-...", expires_at_ms = 1746300000000 }
```

The daemon automatically refreshes tokens when they're within 5 minutes of expiry.

---

## Per-Provider Options

Each `[[providers]]` entry supports optional fields beyond `name`, `kind`, and `auth`:

| Field | Applies to | Description |
|-------|-----------|-------------|
| `base_url` | all | Override the default Anthropic-compatible endpoint |
| `openai_base_url` | zai, deepseek, openai, minimax | Override the OpenAI-compatible endpoint |
| `reasoning_effort` | codex, anthropic | Default reasoning effort for requests that don't specify one (e.g. `"high"`, `"low"`) |
| `thinking_mode` | minimax | How to handle thinking/reasoning content: `"split_only"` (default, keep reasoning fields) or `"strip_all"` (remove all thinking content) |

Example with all options:

```toml
[[providers]]
name = "codex"
kind = "codex"
auth = { type = "codex_auto" }
reasoning_effort = "high"

[[providers]]
name = "minimax"
kind = "minimax"
auth = { type = "api_key", value = "${MINIMAX_API_KEY}" }
thinking_mode = "strip_all"
```

---

## Multi-Provider Setup

```toml
[[providers]]
name = "anthropic"
kind = "anthropic"
auth = { type = "api_key", value = "${ANTHROPIC_API_KEY}" }

[[providers]]
name = "zai"
kind = "zai"
auth = { type = "api_key", value = "${ZAI_API_KEY}" }
openai_base_url = "https://api.z.ai/api/paas/v4"

[[routing]]
match = { model = "glm-*" }
provider = "zai"

[[routing]]
match = { model = "*" }
provider = "anthropic"
fallback = ["zai"]
```

- `glm-*` models → Z.ai
- Everything else → Anthropic, with Z.ai as fallback on 5xx

### Z.ai Coding Plan vs Pay-As-You-Go

Z.ai routes requests to different billing ledgers based on the auth header:

| Auth header sent | Billed against |
|---|---|
| `Authorization: Bearer <token>` | Coding Plan quota |
| `x-api-key: <token>` | Pay-as-you-go balance |

If you're on the **GLM Coding Plan**, you need *both* of:

1. `type = "bearer"` — not `type = "api_key"`. Z.ai routes the two headers to different ledgers.
2. `openai_base_url = "https://api.z.ai/api/coding/paas/v4"` — the `coding/` prefix is what selects the Coding Plan ledger for OpenAI-format requests. Without it, requests hit the PAYG ledger.

```toml
[[providers]]
name = "zai"
kind = "zai"
auth = { type = "bearer", value = "${ZAI_CODING_PLAN_TOKEN}" }
openai_base_url = "https://api.z.ai/api/coding/paas/v4"
```

The default Anthropic-compatible URL (`https://api.z.ai/api/anthropic`) already routes to the Coding Plan when authenticated with Bearer, so no override is needed for clients that speak Anthropic format.

| Endpoint | Coding Plan | PAYG |
|---|---|---|
| `https://api.z.ai/api/anthropic/v1/messages` | ✓ | ✓ |
| `https://api.z.ai/api/coding/paas/v4/chat/completions` | ✓ | — |
| `https://api.z.ai/api/paas/v4/chat/completions` | — | ✓ |

A Coding Plan request that lands on the PAYG endpoint surfaces as `1113 Insufficient balance or no resource package` even when the plan has quota.

Pay-as-you-go users can use either header on `/api/paas/v4`; `type = "api_key"` matches the Anthropic SDK default.

### DeepSeek

DeepSeek provides an OpenAI-compatible endpoint. Configure it with `kind = "deepseek"`:

```toml
[[providers]]
name = "deepseek"
kind = "deepseek"
auth = { type = "bearer", value = "${DEEPSEEK_API_KEY}" }

[[routing]]
match = { model = "deepseek-*" }
provider = "deepseek"
```

DeepSeek only speaks the OpenAI chat-completions format — requests via `/v1/messages` (Anthropic format) will return an error. Route all DeepSeek traffic through `/v1/chat/completions`.

The default base URL is `https://api.deepseek.com/v1`. Override it with `base_url` if needed.

| Auth config | OpenAI format (`/v1/chat/completions`) |
|---|---|
| `type = "bearer"` | `Authorization: Bearer <key>` |
| `type = "api_key"` | auto-converted to `Bearer` |

The `bearer` auth type is recommended. Use `api_key` only if your key comes from a source (e.g. the Anthropic SDK) that defaults to `x-api-key` headers.

Available models: `deepseek-v4-pro`, `deepseek-v4-flash`.

### MiniMax

MiniMax provides an Anthropic-compatible endpoint and an OpenAI-compatible endpoint. Configure it with `kind = "minimax"`:

```toml
[[providers]]
name = "minimax"
kind = "minimax"
auth = { type = "api_key", value = "${MINIMAX_API_KEY}" }

[[routing]]
match = { model = "MiniMax-*" }
provider = "minimax"
```

MiniMax accepts the Anthropic format (`/v1/messages`) by default via `https://api.minimaxi.com/anthropic`. The OpenAI-compatible endpoint at `https://api.minimaxi.com/v1` is also available via `openai_base_url`.

**Thinking mode:** MiniMax models (M2.x, M3) produce thinking/reasoning content in responses. The proxy can strip or preserve this content via the per-provider `thinking_mode` config:

```toml
[[providers]]
name = "minimax"
kind = "minimax"
auth = { type = "api_key", value = "${MINIMAX_API_KEY}" }
thinking_mode = "split_only"  # default — strip internal tags but keep reasoning_content/reasoning_details
# thinking_mode = "strip_all"  # strip all thinking content entirely
```

The proxy automatically injects `reasoning_split: true` into requests so MiniMax separates thinking content from the main response.

---

## Multiple Accounts

Define multiple providers with the same `kind` but different names:

```toml
[[providers]]
name = "anthropic-work"
kind = "anthropic"
auth = { type = "api_key", value = "${ANTHROPIC_WORK_KEY}" }

[[providers]]
name = "anthropic-personal"
kind = "anthropic"
auth = { type = "api_key", value = "${ANTHROPIC_PERSONAL_KEY}" }

[[providers]]
name = "anthropic-oauth"
kind = "anthropic"
auth = { type = "anthropic_oauth", access_token = "...", refresh_token = "...", expires_at_ms = 1746300000000 }
```

---

## Load Balancing

### Strategy: `round_robin`

Rotate requests across all providers in the pool. On 429/5xx, skip that provider and try the next.

```toml
[[routing]]
match = { model = "*" }
strategy = "round_robin"
provider = "anthropic-work"
fallback = ["anthropic-personal", "anthropic-oauth"]
```

Behavior:

```
Request 1 → anthropic-work
Request 2 → anthropic-personal
Request 3 → anthropic-oauth
Request 4 → anthropic-work    ← rotates back
...
```

When a provider returns 429 (rate limited):
1. That provider is marked as "cooling down" (uses `Retry-After` header, defaults to 60s)
2. The next provider in the pool handles the request
3. When cooldown expires, the provider rejoins rotation

When **all** providers are rate limited:
```
HTTP 429 Too Many Requests
Retry-After: 23
{"error":{"type":"rate_limit_error","message":"all 3 providers in round-robin pool are rate-limited","retry_after":23}}
```

### Strategy: `failover` (default)

Always try `provider` first, then `fallback` in order on 5xx/error. This is the default if you don't specify `strategy`.

```toml
[[routing]]
match = { model = "*" }
strategy = "failover"     # optional, this is the default
provider = "anthropic"
fallback = ["zai"]
```

---

## Priority

Control rule evaluation order independent of TOML position. Lower number = higher priority = checked first.

```toml
# Checked SECOND (priority=10)
[[routing]]
match = { model = "glm-*" }
priority = 10
provider = "zai"

# Checked FIRST (priority=1)
[[routing]]
match = { model = "*" }
priority = 1
strategy = "round_robin"
provider = "anthropic-a"
fallback = ["anthropic-b"]
```

Without `priority`, rules are checked in TOML order.

---

## Namespace Routing

A model name is resolved in this order:

1. **Exact `models[]` name** (e.g. `smart`, or any name you defined literally — it may even contain `/`).
2. **`credential/model` namespace** — prefix the model with a credential name and `/` to go straight to that credential.
3. **Wildcard `models[]` names** (`minimax-*`, `*`), first match in list order.

```
<credential-name>/<model>
```

| Client sends | Routed to | Upstream receives |
|---|---|---|
| `zai/glm-5` | credential `zai` | `{"model":"glm-5"}` |
| `anthropic-work/claude-sonnet-4` | credential `anthropic-work` | `{"model":"claude-sonnet-4"}` |
| `glm-5` | exact name, else wildcard entries in list order | per the matching target's `model` |

The proxy strips the prefix before forwarding, so the upstream only sees the bare model name. A namespace
request **inherits** `thinking_level`, `thinking_force` and `format` from the first `models[]` entry (list order)
whose name matches the bare model and which has a target on that credential; with no such entry the defaults
apply. A credential in `monitor` or `disabled` mode does not resolve.

If the namespace doesn't match any usable credential name (and no exact model has that name), the proxy returns:

```
400 Bad Request: unknown provider namespace 'nonexistent'
```

This is useful when you have several credentials of the same kind and want explicit control over which one
handles a request, or when testing a specific credential without changing the model list.

---

## OAuth Setup

### Via TUI (recommended)

```bash
# Terminal 1: start the proxy
cargo run -p hub

# Terminal 2: start the admin TUI
cargo run -p hub-tui
```

In the TUI:
1. Select a provider → **Edit Auth**
2. Choose **OAuth (Anthropic)**
3. A browser opens to `claude.ai/oauth/authorize`
4. Log in with your Anthropic account
5. Anthropic shows a `code#state` value
6. Copy the code part (before `#`) and paste into the TUI
7. Done — your config is updated with `anthropic_oauth` auth

The daemon handles refresh automatically.

### What happens under the hood

1. Proxy generates PKCE codes (verifier + challenge + state)
2. Browser opens the Anthropic authorize URL
3. After login, Anthropic redirects to a manual-callback page showing the code
4. You paste the code back
5. Proxy exchanges the code for tokens at Anthropic's token endpoint
6. Tokens are saved to config as `anthropic_oauth`
7. Background task refreshes tokens every 60 seconds when within 5 minutes of expiry
8. If a request gets 401, the proxy refreshes and retries once

---

## Admin API

The proxy serves admin endpoints on the same port (`127.0.0.1:8787`). Every
`/admin/*` route needs a signed-in session: `POST /auth/login` with
`{"username","password"}` sets the `llm_hub_session` cookie and returns the same
token for `Authorization: Bearer`. Each route also needs a permission
(`usage.read`, `credentials.read`, `credentials.write`, `models.write`,
`settings.write`; the `admin` role holds all). Users, roles and keys live under
`/auth/*` (`keys.manage`, `users.manage`). `GET /healthz` needs nothing.

| Endpoint | Method | Description |
|----------|--------|-------------|
| `/admin/status` | GET | Uptime, request counts by provider/status |
| `/admin/config` | GET | Current config (secrets included; `credentials.read`) |
| `/admin/config` | PUT | Update config + hot reload |
| `/admin/requests/recent?limit=N&key=ID` | GET | Last N request rows (your own unless `usage.read_all`) |
| `/admin/usage/summary` | GET | Aggregate usage (daily totals, per-model breakdowns) |
| `/admin/account/usage` | GET | Provider account balances and quota status |
| `/admin/quota/status` | GET | Per-provider quota health (remaining, reset time) |
| `/admin/credentials` | POST | Add a credential |
| `/admin/credentials/:name` | PUT / DELETE | Update (or rename) / delete a credential; 409 while a model target or quota rule names it |
| `/admin/credentials/:name/test` | POST | Ping a credential with a minimal request |
| `/admin/models` | PUT | Replace the model list |
| `/admin/settings` | PUT | Port, affinity, retries/timeout |
| `/admin/oauth/anthropic/start` | POST | Start OAuth PKCE flow |
| `/admin/oauth/anthropic/complete` | POST | Complete OAuth with pasted code |

### Quick test:

```bash
# Sign in (the cookie jar keeps the session)
curl -c /tmp/hub -H "content-type: application/json" \
  -d '{"username":"admin","password":"..."}' http://127.0.0.1:8787/auth/login

# Status
curl -b /tmp/hub http://127.0.0.1:8787/admin/status | jq

# Test a credential
curl -b /tmp/hub -X POST http://127.0.0.1:8787/admin/credentials/anthropic/test \
  -H "content-type: application/json" \
  -d '{"model":"claude-sonnet-4-20250514"}'
```

---

## API Documentation (Swagger UI)

The proxy serves interactive API documentation on a **separate port** (default: 8788).

| URL | Description |
|-----|-------------|
| `http://127.0.0.1:8788/swagger-ui/` | Swagger UI — try all endpoints from the browser |
| `http://127.0.0.1:8788/redoc` | ReDoc — clean, readable API reference |
| `http://127.0.0.1:8788/api-docs/openapi.json` | Raw OpenAPI 3.0 JSON spec |

All 15 endpoints are documented with request/response schemas:
- **Proxy**: `/v1/messages`, `/v1/messages/count_tokens`, `/v1/chat/completions`
- **Admin**: status, config, recent requests, usage, quotas, provider testing, OAuth

### Configuration

```toml
# docs server port (default: 8788)
docs_port = 8788

# disable the docs server entirely (default: true)
docs_enabled = false
```

### Quick test:

```bash
# Open in browser
open http://127.0.0.1:8788/swagger-ui/

# Or fetch the spec directly
curl http://127.0.0.1:8788/api-docs/openapi.json | jq .info
```

---

## Full Config Example

This TOML shows the **legacy** `[[providers]]` / `[[routing]]` shape for reference only; it can no longer be imported. Express the same setup as `credentials[]` + `models[]` (see [`specs/provider-config.md`](specs/provider-config.md)) and apply it through the admin API, TUI or web UI.

```toml
# Legacy-shape example (reference only)

[[providers]]
name = "anthropic-a"
kind = "anthropic"
auth = { type = "anthropic_oauth", access_token = "sk-ant-oat-aaa", refresh_token = "sk-ant-oar-aaa", expires_at_ms = 1746300000000 }

[[providers]]
name = "anthropic-b"
kind = "anthropic"
auth = { type = "api_key", value = "${ANTHROPIC_B_KEY}" }

[[providers]]
name = "anthropic-c"
kind = "anthropic"
auth = { type = "api_key", value = "${ANTHROPIC_C_KEY}" }

[[providers]]
name = "zai"
kind = "zai"
auth = { type = "api_key", value = "${ZAI_API_KEY}" }
openai_base_url = "https://api.z.ai/api/paas/v4"

[[providers]]
name = "minimax"
kind = "minimax"
auth = { type = "api_key", value = "${MINIMAX_API_KEY}" }
thinking_mode = "split_only"

# Opus models: round-robin across 3 Anthropic accounts
[[routing]]
match = { model = "claude-opus-*" }
priority = 1
strategy = "round_robin"
provider = "anthropic-a"
fallback = ["anthropic-b", "anthropic-c"]

# GLM models: send to Z.ai
[[routing]]
match = { model = "glm-*" }
priority = 2
provider = "zai"

# Everything else: failover from A → B → Z.ai
[[routing]]
match = { model = "*" }
priority = 10
strategy = "failover"
provider = "anthropic-a"
fallback = ["anthropic-b", "zai"]
```

---

## Running

```bash
# Development
cargo run -p hub

# With debug logging
RUST_LOG=debug cargo run -p hub

# Release build
cargo build --release --workspace
./target/release/llm-hub
```

The proxy binds to `127.0.0.1:8787` by default. Configure the port via the admin API or TUI:

```bash
# Via admin API
curl -X PUT http://127.0.0.1:8787/admin/settings \
  -H "content-type: application/json" \
  -d '{"port": 9000}'
```

---

## Verifying It Works

After starting the proxy, here are three ways to confirm it's routing requests correctly.

### 1. Quick health check

```bash
# Is the proxy responding? (no sign-in needed)
curl -s http://127.0.0.1:8787/healthz
```

`ok` means the proxy is running.

### 2. Test a credential via admin API

```bash
# Sends a minimal request through to the upstream provider
curl -s -b /tmp/hub -X POST http://127.0.0.1:8787/admin/credentials/zai/test \
  -H "content-type: application/json" \
  -d '{"model":"glm-5"}' | jq
```

Replace `zai` with your credential name. A successful response confirms the proxy can reach the upstream and authenticate.

### 3. Send a real request through the proxy

The proxy speaks the **Anthropic Messages API** (`/v1/messages`). Both Anthropic and Z.ai providers use this format.

```bash
curl http://127.0.0.1:8787/v1/messages \
  -H "content-type: application/json" \
  -H "x-api-key: sk-hub-..." \
  -H "anthropic-version: 2023-06-01" \
  -d '{
    "model": "glm-5",
    "max_tokens": 50,
    "messages": [{"role": "user", "content": "Say hello"}]
  }'
```

> **Note:** `x-api-key` (or `Authorization: Bearer`) carries your virtual key. The hub checks it, removes it, and sends the credential's own secret upstream.

A successful response looks like:

```json
{
  "id": "msg_...",
  "type": "message",
  "role": "assistant",
  "model": "glm-5.1",
  "content": [{"type": "text", "text": "Hello! How can I help you today?"}],
  "stop_reason": "end_turn",
  "usage": {"input_tokens": 7, "output_tokens": 10}
}
```

#### Point your tools at it

```bash
# Claude Code (Anthropic format)
ANTHROPIC_BASE_URL=http://127.0.0.1:8787 claude

# OpenCode (OpenAI format — use @ai-sdk/openai-compatible provider)
# See "Configure OpenCode" below
```

### 4. Test the OpenAI-compatible endpoint

```bash
curl http://127.0.0.1:8787/v1/chat/completions \
  -H "content-type: application/json" \
  -H "Authorization: Bearer dummy" \
  -d '{
    "model": "zai/glm-5",
    "max_tokens": 50,
    "messages": [{"role": "user", "content": "Say hello"}]
  }'
```

#### Configure OpenCode

Add this to your `opencode.json`:

```json
{
  "provider": {
    "llm-hub": {
      "npm": "@ai-sdk/openai-compatible",
      "name": "CLI Router",
      "options": {
        "baseURL": "http://127.0.0.1:8787/v1"
      },
      "models": {
        "zai/glm-5.1": { "name": "z.ai/GLM 5.1" },
        "zai/glm-5": { "name": "z.ai/GLM 5" }
      }
    }
  }
}
```

Run `/connect` in OpenCode, select the `llm-hub` provider, and enter any non-empty string as the API key. The proxy replaces it with your configured key.
