# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Project

A Rust workspace named **`cli-router`** with **3 binary apps** and **2 library crates**:

- **`analysis`** — interactive Ratatui TUI that reads the OpenCode SQLite database at
  `~/.local/share/opencode/opencode.db`, Claude Code's JSONL session files, and Codex CLI's
  rollout JSONL files at `~/.codex/sessions/`, then renders token/cost usage as a
  ccusage-style dashboard. Menu-driven, not argv-driven. Has both `lib` and `bin` targets.
- **`proxy`** — localhost HTTP proxy in front of LLM providers (Anthropic, Z.ai, DeepSeek, OpenAI, Codex, MiniMax, Kimi, OpenCode Go, Meta Muse Code). Config is two lists: `credentials[]` (one account/key each) and `models[]` (a model name — exact, virtual like `smart`, or a glob like `minimax-*` — served by ordered `(credential, upstream model)` targets with per-target thinking level and wire format). Resolution: exact model name → `credential/model` namespace override → wildcard (list order); failover or round-robin per model with 429 cooldown; retries + request timeout, affinity-based session stickiness, admin API for live config editing, OAuth flows for Anthropic (PKCE) and OpenAI with automatic token refresh, cross-format translation (Anthropic↔OpenAI), token counting endpoint with local estimation fallback, Swagger/OpenAPI docs via utoipa, and hot reload. Accepts Anthropic (`POST /v1/messages`), OpenAI (`POST /v1/chat/completions`) and OpenAI Responses (`POST /v1/responses`, translated to chat) formats, lists models at `GET /v1/models`, exposes Prometheus metrics at `GET /metrics`, captures token usage from streaming and non-streaming responses, and writes one row per request to a local SQLite file. **Config is stored in SQLite** (single source of truth via `DbConfigRepository`), edited only through the admin API / TUI / web UI. The web UI is served by Caddy (see `docs/superpowers/specs/2026-12-12-proxy-docker-design.md`); admin routes reject non-loopback `Host` headers with 403).
- **`proxy-tui`** — Ratatui admin client for the proxy daemon. Connects to the proxy's admin API to view status, edit config (Credentials tab; Models tab is read-only — edit models in the web UI), manage credentials, test connectivity, and initiate OAuth flows (Anthropic and OpenAI) and the Muse Code device login.
- **`apps/web`** — Vite + React + TypeScript SPA (bun, TanStack Query/Router, shadcn/ui + Tailwind) for the proxy admin API. Not a Cargo crate: built to `apps/web/dist` and served by Caddy.
- **`apps/muse-bridge-extension`** — Chrome MV3 extension (plain JS, loaded unpacked, no build step) that lets the proxy make muse.ai videos in the user's signed-in Chrome. Its service worker keeps a WebSocket to `/bridge/muse-web/ws` and owns a dedicated muse.ai tab; `dom.js` holds all muse.ai page knowledge. Tests: `bun test` in that folder.

Shared libraries:
- **`shared`** — domain types, ports, and pricing adapters used by both apps.
- **`proxy-admin-api`** — wire types (DTOs) for the proxy admin API. Pure data + serde, zero logic. Both the daemon and the TUI depend on this crate so on-the-wire shapes stay in sync.

## Commands

The workspace has 5 crates. Crate directory names match package names one-for-one. `apps/web` is a separate bun project (not a workspace member); use `bun` there (`bun run typecheck | lint | test | build | check:api`).

```bash
# Run a binary
cargo run -p proxy            # HTTP proxy (default 127.0.0.1:8787)
cargo run -p analysis         # TUI dashboard
cargo run -p proxy-tui        # Proxy admin TUI

# Workspace gates
cargo build --workspace       # build everything
cargo check --workspace       # fast type-check
cargo test --workspace        # unit + integration + doc tests
cargo clippy --workspace -- -D warnings
cargo fmt

# Coverage (requires `cargo install cargo-llvm-cov`)
cargo coverage                # summary in terminal
cargo coverage-html           # open HTML report
```

Release binaries land at `target/release/{cli-router-proxy,cli-router-analysis,cli-router-proxy-tui}` after `cargo build --release --workspace`.

## Mise tasks

Development, install, and Docker workflows are exposed as [mise](https://mise.jdx.dev/) file tasks in `mise/tasks/`:

```bash
# Development (the dev proxy runs in Docker; see "Running in Docker" below)
mise run dev:init          # clone prod DB into dev with port override
mise run dev:proxy-tui     # run proxy-tui pointed at the dev proxy
mise run dev:reset         # delete dev DBs, then re-clone from prod
mise run dev:paths         # print resolved dev paths and ports
mise run dev:seed-requests # insert mock requests into the dev DB

# Local (dev) Docker stack — proxy + Caddy + Vite, dev DB, hot reload
mise run local:docker:up      # start the dev stack (http://127.0.0.1:8788/ui/)
mise run local:docker:down    # stop the dev stack
mise run local:docker:logs    # tail dev stack logs
mise run local:docker:clean   # tear down the dev stack + its images/anon volumes

# Production Docker stack — the real service (prod DB, port 8787)
mise run prod:docker:up       # start the prod stack (replaces the old LaunchAgent)
mise run prod:docker:down     # stop the prod stack
mise run prod:docker:logs     # tail prod stack logs
mise run prod:docker:status   # stack status + a curl of /admin/status
mise run prod:docker:restart  # restart the prod proxy container

# Host binaries (the TUI apps stay on the host; they are not containerized)
mise run prod:apps:install            # install proxy-tui + analysis, then start the prod stack
mise run prod:apps:install-proxy-tui  # install proxy-tui into ~/.cargo/bin
mise run prod:apps:install-analysis   # install analysis into ~/.cargo/bin
mise run prod:apps:uninstall          # uninstall all cli-router binaries
mise run prod:deploy                  # install TUI binaries, then start the prod stack

# One-time migration from the old LaunchAgent/systemd service to Docker
mise run prod:service:uninstall   # stop and remove the old proxy service (run before prod:docker:up)

# Shell tests for the mise task helpers
mise run test                   # run all mise/tasks/tests/*.sh
```

Run `mise tasks` for the full list and short aliases.

## Running in Docker

The proxy and its web UI run in Docker containers behind Caddy (see
`docs/superpowers/specs/2026-12-12-proxy-docker-design.md`). `mise run local:docker:up`
starts the dev stack (dev DB, host port 8788, hot reload) and `mise run prod:docker:up`
the real service (prod DB, host port 8787, replacing the old LaunchAgent/systemd unit).

**Stack layout:**
- `docker-compose.yml` — base (prod): `proxy` + `caddy`, project `cli-router`, no host ports.
- `docker-compose.override.yml` — dev overrides: project `cli-router-dev`, `dev` build targets, `web` (Vite), bind mounts.
- `.docker/compose/ports/*.yml` — published host ports, added only when their `HOST_MACHINE_<SERVICE>_PORT` variable is set. Defaults live in `mise.toml` `[env]` (`HOST_MACHINE_CADDY_PORT=8788`, `HOST_MACHINE_PROD_CADDY_PORT=8787`); `mise.local.toml.example` documents `false` to unpublish.
- `.docker/caddy/Caddyfile` — single entrypoint: serves `/ui` (static in prod, Vite in dev) and reverse-proxies everything else to the proxy.
- `crates/proxy/Dockerfile` and `apps/web/Dockerfile` — `dev` / `builder` / `runner` stages.

**Live-DB rule.** `proxy.db` runs in WAL mode, and a host process cannot safely
open it while a container holds it. Never copy a live WAL DB on the host. While a
stack is up, only its container opens that stack's `proxy.db`; for ad-hoc SQL against
a live DB, run sqlite3 in the container instead:

```bash
docker compose -p cli-router exec -T proxy sqlite3 ~/.local/share/cli-router/proxy.db ".backup /tmp/proxy-backup.db"
```

**One-time migration** from the old LaunchAgent/systemd service: run
`mise run prod:service:uninstall`, then `mise run prod:docker:up`. The old
`~/.cargo/bin/cli-router-proxy` binary can be removed with `cargo uninstall proxy`
(optional). Enable "Start Docker Desktop when you sign in" so the prod stack comes
back after a reboot (the containers use `restart: unless-stopped`).

**Host `analysis` and `pricing.db`.** `pricing.db` lives in the bind-mounted data
directory too. The `analysis` TUI on the host may write it while the proxy container
reads it — an accepted risk (the proxy only reads pricing; SQLite locking covers it).
Do not run other host tools that write `proxy.db`.

Tests live alongside code (`#[cfg(test)] mod tests`), as crate-level integration tests under `crates/<crate>/tests/`, and as `///` doc examples on public value-object constructors.

## Architecture (at a glance)

Five crates, two enforcement levels.

```
crates/
├── shared/              # library — code consumed by BOTH apps
│   └── src/
│       ├── domain/         entities, value objects, services (pure types)
│       ├── application/    ApplicationError, Clock + PricingRepository ports, shared test fakes
│       └── adapters/       AdapterError, SystemClock, SqlitePricingRepository,
│                           CompositePricingRepository, shared SQLite connection helpers
│
├── analysis/            # APP 1 — Ratatui TUI binary `analysis`
│   └── src/
│       ├── application/    UsageRepository + PricingSource ports,
│       │                   GetDashboard / GetPricing / SyncPricing use cases, dtos,
│       │                   FakeUsageRepository
│       ├── adapters/       SqliteUsageRepository, ClaudeCodeUsageRepository,
│       │                   CodexUsageRepository, DispatchingUsageRepository,
│       │                   LiteLlmPricingSource, presenters, view models
│       ├── tui/            framework ring — ratatui renderer, AppState, event loop,
│       │                   terminal setup, controllers
│       ├── lib.rs          library root (shared types for tests)
│       └── main.rs         composition root
│
├── apps/web/            # Vite + React SPA served by Caddy at /ui
│   ├── src/                routes (Credentials, Models, Quota, Settings, Status, Usage,
│   │                       Requests, Account), shadcn/ui components
│   ├── openapi.json        snapshot of the proxy OpenAPI spec (types are generated from it)
│   └── dist/               build output served by Caddy (built by apps/web/Dockerfile)
│
├── proxy-admin-api/     # library — shared DTOs for admin API
│   └── src/lib.rs          AuthPayload, ConfigPayload, StatusResponse, etc.
│
├── proxy-tui/           # APP 3 — Ratatui admin client binary `proxy-tui`
│   └── src/
│       ├── app.rs          TUI state machine (EditAuthModal, OAuthAwaitingCode, etc.)
│       ├── client.rs       HTTP client for the proxy admin API
│       ├── ui.rs           Ratatui rendering (status, config, edit modals)
│       ├── validate.rs     Input validation helpers
│       ├── views/          account.rs (balances, quota, per-model breakdown),
│       │                   usage.rs (aggregate usage summaries)
│       ├── terminal.rs     terminal setup/teardown
│       └── main.rs         event loop
│
└── proxy/               # APP 2 — axum HTTP proxy binary `proxy`
    └── src/
        ├── domain/         RequestStart, RequestUsage, UsageRecord, UsageState,
    │                   RequestStatus, ProviderAccountUsage, UsageSummary,
    │                   DailyTotal, ModelTotal, QuotaSnapshot,
    │                   QuotaCheck, AccountUsageStatus, ModelBreakdownItem
        ├── application/    Provider + RequestLogPort + RequestLogReadPort +
    │                   UsageParser + ConfigRepository + QuotaPort ports,
    │                   HandleMessages use case (with ApiFormat for dual-protocol,
    │                   UpstreamResponse, BoxedByteStream),
    │                   admin use cases (GetStatus, GetConfig, UpdateConfig,
    │                   TestProvider, GetRecentRequests, GetUsageSummary,
    │                   GetAccountUsage, GetQuotaStatus,
    │                   StartAnthropicOAuth, CompleteAnthropicOAuth,
    │                   StartOpenAiOAuth, CompleteOpenAiOAuth,
    │                   credential CRUD, UpdateModels/Quota/Settings, credential kinds)
    ├── adapters/
    │   ├── providers/  AnthropicProvider, ZaiProvider, DeepSeekProvider,
    │   │               OpenAiProvider (OpenAI-compatible with OAuth),
    │   │               CodexProvider (Codex CLI with CodexAuto auth),
    │   │               MinimaxProvider (MiniMax with configurable thinking_mode,
    │   │               reasoning_split injection, thinking content stripping),
    │   │               minimax_stream (stream/buffer thinking content filters),
    │   │               RoutingProvider (exact → namespace → wildcard model resolution,
    │   │               per-target thinking/format, load balancing),
    │   │               LiveProvider (hot reload), builder, affinity (conversation
    │   │               hashing for session stickiness),
    │   │               messages_protocol (shared forward/forward_openai logic),
    │   │               token_refresh (background OAuth refresh)
    │   │   └── account_usage/  AnthropicAccountUsage, ZaiAccountUsage,
    │   │                        DeepSeekAccountUsage, CodexAccountUsage,
    │   │                        MinimaxAccountUsage, KimiAccountUsage,
    │   │                        OpencodeGoAccountUsage, NoopAccountUsage
    │   ├── oauth/      anthropic (PKCE flow), openai (OAuth flow),
    │   │               muse (Meta device-code login → minted bearer key)
    │   ├── storage/    SqliteRequestLogRepository, DbConfigRepository
    │   │               (SQLite-backed config, single source of truth),
    │   │               schema migrations, SqliteMuseBridgeStore (muse_bridge
    │   │               table: bridge/MCP tokens, job timeout), FsVideoFiles
    │   │               (muse-videos/ + muse-inputs/ next to proxy.db)
    │   ├── usage/      AnthropicSseParser
    │   ├── translation/  anthropic_to_openai (request/response/stream),
    │   │                 openai_to_anthropic (request/response/stream),
    │   │                 stream_wrap
    │   ├── quota/      quota enforcement
    │   └── bridge/     BridgeHub (one Chrome extension session, FIFO render
    │                   queue, chunk reassembly, timeouts) + wire protocol
    ├── config.rs        config types (ProviderKind: anthropic, zai, deepseek,
    │                   openai, codex, minimax, kimi, opencode_go, muse; AuthConfig: Passthrough, ApiKey,
    │                   Bearer, AnthropicOAuth, OpenAiOAuth, CodexAuto; CredentialConfig,
    │                   ModelEntry, ModelTarget {credential, model, thinking_level,
    │                   thinking_force, format}; docs_port, docs_enabled;
    │                   per-credential thinking_mode / sanitize_empty_tools /
    │                   format_mode / max_concurrent quirks.
    │                   Auth values are stored/sent verbatim — no ${ENV}
    │                   interpolation).
    │                   SQLite is the single source of truth; config is
    │                   serialized as JSON via serde. Edit only through the
    │                   admin API / TUI (hot reload).
        ├── frameworks/     framework ring — axum router (`/v1/messages`,
        │                   `/v1/messages/count_tokens`, `/v1/chat/completions`,
        │                   `/v1/responses`, `/v1/models`, `/metrics`, `/admin/*`), admin handler glue, openapi (utoipa spec,
        │                   Swagger UI, ReDoc), TeedStream, ProxyError IntoResponse,
        │                   host_guard (loopback Host check for /admin)
        │                   muse_bridge + mcp: muse.ai video tools for Claude Desktop —
        │                   `POST /mcp` (JSON-RPC, Bearer MCP token; tools muse_generate_video,
        │                   muse_get_video, muse_list_videos, muse_cancel_video,
        │                   muse_bridge_status), `GET /bridge/muse-web/ws` (extension,
        │                   token + chrome-extension Origin), `GET /muse-videos/{name}`,
        │                   `GET /admin/bridge/muse-web`, `POST …/tokens/rotate`,
        │                   `PUT …/settings`; all behind the loopback Host guard
        │                   Config-editing admin routes (serialized under one write lock):
        │                   `POST /admin/credentials`, `PUT|DELETE /admin/credentials/{name}`
        │                   (409 when a model target or quota rule still names it, or on
        │                   duplicate/rename-onto-existing), `POST /admin/credentials/{name}/test`,
        │                   `PUT /admin/models` (the whole model list), `PUT /admin/quota`,
        │                   `PUT /admin/settings` (port, affinity, retries/timeout),
        │                   `GET /admin/credential-kinds` (incl. `suggested_models`).
        │                   OAuth start/complete bodies name the target with `credential_name`.
        │                   A whole-config `PUT /admin/config` that omits `models`/`router`
        │                   resets them — use the section endpoints.
        └── main.rs         composition root
```

### Dependency rule (clean architecture)

Inside each app, four concentric rings — dependencies point strictly inward:

```
frameworks/tui  →  adapters  →  application  →  domain
```

- **`domain/`** — entities, value objects, pure services. Depends only on `std` + `chrono`.
- **`application/`** — use cases + ports (trait definitions). Depends only on `domain` and (where needed) the workspace `shared::application::ports::*` for cross-cutting ports like `Clock`, `PricingRepository`.
- **`adapters/`** — concrete implementations of ports (gateways, presenters, view models). Depends on `application` + `domain`.
- **`frameworks/`** (or `tui/` in analysis) — drivers (axum, ratatui, crossterm). Depends on all inner rings.
- **`main.rs`** — composition root. The only file that constructs concrete adapter/framework types and wires them together.

### Two enforcement levels

- **Cargo-level** between `shared`/`proxy-admin-api` and the apps: `shared/Cargo.toml` and `proxy-admin-api/Cargo.toml` have zero deps on `analysis` or `proxy`. The compiler refuses any reverse import. Apps depend on them via `path = "../shared"`.
- **Module-level** within each app: rings (`domain/`, `application/`, `adapters/`, `frameworks/`) are convention-enforced — `cargo` doesn't catch a `crate::frameworks::*` import inside `crate::application/`, but the spec defines it as a violation and `rg` greps catch it in code review.

### Key data flows

**Proxy request path:**
```
Client → axum handler (`/v1/messages`, `/v1/messages/count_tokens`,
  or `/v1/chat/completions`)
  → HandleMessages use case (ApiFormat::Anthropic | ApiFormat::OpenAI)
  → LiveProvider → RoutingProvider (exact model name → credential/model namespace
    → wildcard model; failover / round-robin over targets with 429 cooldown)
  → AnthropicProvider/ZaiProvider/DeepSeekProvider/OpenAiProvider/CodexProvider/MinimaxProvider
  → messages_protocol::forward / forward_openai (auth injection,
    streaming/buffered; cross-format translation if needed)
  → Upstream → response → usage logging
```

**OAuth token lifecycle (Anthropic):**
```
TUI → POST /admin/oauth/anthropic/start → PKCE codes generated
TUI → browser opens authorize URL → user pastes code back
TUI → POST /admin/oauth/anthropic/complete → exchange code for tokens
  → AuthConfig::AnthropicOAuth stored in DB
  → Background task (token_refresh.rs) refreshes every 60s, persists to DB
  → 401-retry safety net in messages_protocol::forward
```

**OAuth token lifecycle (OpenAI):**
```
TUI → POST /admin/oauth/openai/start → OAuth URL + state generated
TUI → browser opens authorize URL → user pastes code back
TUI → POST /admin/oauth/openai/complete → exchange code for tokens
  → AuthConfig::OpenAiOAuth stored in DB
  → Background task refreshes, persists to DB
```

**Codex auto-auth:**
```
AuthConfig::CodexAuto → proxy reads ~/.codex/auth.json at startup
  and during background refresh. No tokens in config/DB.
```

## Rules

Detailed conventions live in `.claude/rules/`:

- [`data-shape.md`](rules/data-shape.md) — SQL/JSON invariants every query relies on (assistant-role filter, epoch-ms timestamps, COALESCE, session vs. message metadata, two-key pricing lookup).
- [`module-boundaries.md`](rules/module-boundaries.md) — what belongs in which ring and why.
- [`rust-style.md`](rules/rust-style.md) — repo-specific Rust conventions (per-ring error types, `#[allow(dead_code)]` query helpers, dependency policy).

## Design docs

- **Provider config spec** — `docs/specs/provider-config.md` (source of truth: field meanings, provider kinds, auth types, per-provider setup).
- **OAuth refresh token support** — plan `docs/superpowers/plans/2026-05-03-oauth-refresh-token.md`.
- **Provider namespace routing** — spec `docs/superpowers/specs/2026-05-03-provider-namespace-design.md`, plan `docs/superpowers/plans/2026-05-03-provider-namespace.md`.
- **Load balancing** — spec `docs/superpowers/specs/2026-05-03-load-balancing-design.md`.
- **OpenAI chat completions endpoint** — spec `docs/superpowers/specs/2026-05-03-openai-chat-completions-design.md`, plan `docs/superpowers/plans/2026-05-03-openai-chat-completions.md`.
- **Cross-format translation** — spec `docs/superpowers/specs/2026-05-03-cross-format-translation-design.md`.
- **Sticky auth / affinity** — spec `docs/superpowers/specs/2026-05-03-sticky-auth-design.md`, plan `docs/superpowers/plans/2026-05-03-sticky-auth.md`.
- **Quota tracking** — spec `docs/superpowers/specs/2026-05-03-quota-tracking-design.md`, plan `docs/superpowers/plans/2026-05-03-quota-tracking.md`.
- **TUI usage dashboard** — spec `docs/superpowers/specs/2026-05-03-proxy-tui-usage-dashboard-design.md`, plan `docs/superpowers/plans/2026-05-03-proxy-tui-usage-dashboard.md`.
- **TUI provider CRUD** — spec `docs/superpowers/specs/2026-05-04-tui-provider-crud-design.md`, plan `docs/superpowers/plans/2026-05-04-tui-provider-crud.md`.
- **Account usage** — spec `docs/superpowers/specs/2026-05-05-account-usage-design.md`, plan `docs/superpowers/plans/2026-05-05-account-usage.md`.
- **TUI config wizard** — spec `docs/superpowers/specs/2026-05-09-tui-config-wizard-design.md`, plan `docs/superpowers/plans/2026-05-09-tui-config-wizard.md`.
- **DeepSeek provider account** — spec `docs/superpowers/specs/2026-05-11-deepseek-provider-account-design.md`, plan `docs/superpowers/plans/2026-05-11-deepseek-provider-account.md`.
- **OpenAI provider** — spec `docs/superpowers/specs/2026-05-18-openai-provider-design.md`, plan `docs/superpowers/plans/2026-05-18-openai-provider.md`.
- **Codex provider** — spec `docs/superpowers/specs/2026-05-18-codex-provider-design.md`, plan `docs/superpowers/plans/2026-05-18-codex-provider.md`.
- **Codex auto-auth** — spec `docs/superpowers/specs/2026-05-18-codex-auto-auth-design.md`, plan `docs/superpowers/plans/2026-05-18-codex-auto-auth.md`.
- **DB config** — spec `docs/superpowers/specs/2026-05-18-db-config-design.md`, plan `docs/superpowers/plans/2026-05-18-db-config.md`.
- **Swagger OpenAPI** — spec `docs/superpowers/specs/2026-05-19-swagger-openapi-design.md`, plan `docs/superpowers/plans/2026-05-19-swagger-openapi.md`.
- **Codex account usage** — spec `docs/superpowers/specs/2026-05-21-codex-account-usage-design.md`, plan `docs/superpowers/plans/2026-05-21-codex-account-usage.md`.
- **Codex reasoning effort** — spec `docs/superpowers/specs/2026-05-23-codex-reasoning-effort-design.md`, plan `docs/superpowers/plans/2026-05-23-codex-reasoning-effort.md`.
- **Proxy TUI config UI** — spec `docs/superpowers/specs/2026-05-23-proxy-tui-config-ui-design.md`, plan `docs/superpowers/plans/2026-05-23-proxy-tui-config-ui-polish.md`.
- **Dashboard pricing key explanation** — spec `docs/superpowers/specs/2026-05-24-dashboard-pricing-key-explanation-design.md`, plan `docs/superpowers/plans/2026-05-24-dashboard-pricing-key-explanation.md`.
- **Pricing lookup correction** — spec `docs/superpowers/specs/2026-05-24-pricing-lookup-correction-design.md`, plan `docs/superpowers/plans/2026-05-24-pricing-lookup-correction.md`.
- **MiniMax thinking cleanup** — plan `docs/superpowers/plans/2026-06-05-minimax-thinking-cleanup.md`.
- **MiniMax thinking mode config** — plan `docs/superpowers/plans/2026-06-05-minimax-thinking-mode-config.md`.
- **Codex usage source** — spec `docs/superpowers/specs/2026-08-08-codex-usage-source-design.md`, plan `docs/superpowers/plans/2026-08-08-codex-usage-source.md`.
- **OpenCode Go provider** — spec `docs/superpowers/specs/2026-08-14-opencode-go-provider-design.md`, plan `docs/superpowers/plans/2026-08-14-opencode-go-provider.md`.
- **Muse Code provider (device login)** — spec `docs/superpowers/specs/2026-12-11-muse-provider-design.md`.
- **Model-list split (credentials + models)** — spec `docs/superpowers/specs/2026-12-13-model-list-split-design.md`, plan `docs/superpowers/plans/2026-12-13-model-list-split.md`; config reference `docs/specs/provider-config.md`.
- **Proxy web UI** — spec `docs/superpowers/specs/2026-12-12-proxy-web-ui-design.md`, plan `docs/superpowers/plans/2026-12-12-proxy-web-ui.md`.
- **Proxy in Docker** — spec `docs/superpowers/specs/2026-12-12-proxy-docker-design.md`, plan `docs/superpowers/plans/2026-12-12-proxy-docker.md`.
- **muse.ai video bridge** (MCP tools + Chrome extension) — spec `docs/superpowers/specs/2026-12-14-muse-web-bridge-design.md`, plan `docs/superpowers/plans/2026-12-14-muse-video-bridge.md`.
- **LiteLLM-style gateway** (aliases, `/v1/models`, `/v1/responses`, retries/timeout, metrics) — spec `docs/superpowers/specs/2026-12-13-litellm-style-gateway-design.md`, plan `docs/superpowers/plans/2026-12-13-litellm-style-gateway.md`.

Consult these for motivation before changing data shapes, ring boundaries, or proxy contracts.
