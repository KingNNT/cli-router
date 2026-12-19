# llm-hub

A Rust workspace with three binary apps and two shared library crates:

- **`hub`** (binary `llm-hub`) — localhost HTTP proxy in front of LLM providers (Anthropic, Z.ai, DeepSeek, OpenAI, Codex, MiniMax) with a two-list config (`credentials[]` + `models[]`), admin API, OAuth flows for Anthropic and OpenAI with automatic token refresh, cross-format translation (Anthropic↔OpenAI), Swagger/OpenAPI docs, and hot reload. Captures token usage to SQLite per request. Config stored in SQLite (single source of truth).
- **`hub-tui`** — terminal admin client for the proxy. View status, edit config, manage credentials, test connectivity, and run OAuth flows (Anthropic and OpenAI) — all from the terminal.
- **`collector`** (binary `llm-hub-collector`) — sends the usage OpenCode, Claude Code and Codex record on a machine to the hub, which shows it in the web UI under **Local usage**. One run sends what is new and exits; see [`docs/collector.md`](docs/collector.md).

Shared libraries:
- **`shared`** — domain types, pricing logic, and adapters used by all apps.
- **`hub-api`** — wire types (DTOs) that keep the proxy daemon and the TUI client in sync.

Built with [axum](https://github.com/tokio-rs/axum) (proxy), [Ratatui](https://ratatui.rs/) (TUIs), and clean-architecture principles.

## Features

### `hub` — HTTP proxy with usage capture and admin control plane

- **Credentials and models** — config is two lists: `credentials[]` (one account/key each: Anthropic, Z.ai, DeepSeek, OpenAI, Codex, MiniMax, …) and `models[]` (a model name — exact, virtual like `smart`, or a wildcard like `minimax-*` — served by ordered `(credential, upstream model)` targets with failover or round-robin and fallback). Resolution: exact model name → `credential/model` namespace override (e.g. `zai/glm-5`) → wildcard names in list order.
- **Dual-protocol support** — accepts both Anthropic (`/v1/messages`) and OpenAI (`/v1/chat/completions`) request formats with automatic cross-format translation. Works with Claude Code, OpenCode, Cursor, Codex CLI, and any OpenAI-compatible client.
- **Per-target settings** — each model target carries its own `thinking_level`/`thinking_force` and wire `format` (`anthropic` | `openai` | `responses`); target `model: "*"` passes the client's model name through. Responses carry `x-cli-router-provider` (the credential) / `x-cli-router-model`.
- **OpenAI-compatible extras** — `GET /v1/models` (every model name, including wildcard patterns; OpenAI or Anthropic shape) and `POST /v1/responses` (Responses API, translated to Chat Completions so it works with every provider).
- **Retries and timeout** — optional retries for 429/5xx/529/network errors with backoff and a per-attempt upstream timeout (504 on expiry).
- **Prometheus metrics** — `GET /metrics` (signed-in session with `usage.read`): requests, tokens and cost by provider/model, duration histogram, in-flight gauge.
- **Token counting** — `/v1/messages/count_tokens` endpoint with upstream forwarding and local estimation fallback.
- **Streaming support** — forwards SSE streaming and buffered JSON responses unchanged
- **Token usage logging** — parses upstream events to extract input/output/cache token counts, looks up cost, writes to `~/.local/share/cli-router/proxy.db`
- **SQLite-backed config** — config stored in the same SQLite database (single source of truth). Admin API reads/writes DB directly. Per-credential quirks include `thinking_mode` (MiniMax), `sanitize_empty_tools` (Kimi), `format_mode` and `max_concurrent`; thinking level and wire format are set per model target. Details: `docs/specs/provider-config.md`.
- **Admin API** — `GET/PUT /admin/config`, `PUT /admin/{models,quota,settings}`, `POST /admin/credentials`, `PUT|DELETE /admin/credentials/:name`, `GET /admin/credential-kinds`, `GET /admin/status`, `GET /admin/requests/recent`, `GET /admin/usage/summary`, `GET /admin/account/usage`, `GET /admin/quota/status`, `POST /admin/credentials/:name/test`, `POST /admin/oauth/anthropic/{start,complete}`, `POST /admin/oauth/openai/{start,complete}`
- **OAuth** — PKCE-based browser flow for Anthropic, OAuth flow for OpenAI, both with automatic token refresh (background task refreshes tokens every 60s, persists to DB). Codex `CodexAuto` auth reads from `~/.codex/auth.json`.
- **401 retry** — on auth failure, automatically refreshes OAuth token and retries once
- **Hot reload** — config changes via admin API take effect immediately without daemon restart
- **Swagger/OpenAPI docs** — optional docs server (configurable `docs_port`) with utoipa annotations on all handlers, Swagger UI, and ReDoc

### `hub-tui` — admin terminal client

- **Status view** — uptime, request counts by credential and status
- **Config editor** — organized tabs (Credentials, Models (read-only; edit models in the web UI), Quotas, Settings) with keyboard and mouse navigation. Structured forms for all config fields.
- **Account view** — credential balances, quota status, and per-model usage breakdown
- **Usage view** — aggregate usage summaries (daily totals, per-model breakdowns) from the proxy request log
- **OAuth flow** — start/complete Anthropic and OpenAI OAuth with browser-based flows
- **Credential testing** — ping any configured credential to verify connectivity
- **First-run wizard** — guided setup when no config file exists

### `collector` — usage collector

- **Three sources** — OpenCode's SQLite database, Claude Code's JSONL transcripts (sub-agents included) and Codex rollout files, all read-only
- **Incremental** — a per-source watermark; re-sending a row is harmless
- **Counts only** — ids, model, tokens and cost; never prompt or response text
- **Scheduled** — launchd and systemd timer examples in [`docs/collector.md`](docs/collector.md)

## Prerequisites

- Rust stable (pinned via `rust-toolchain.toml`)
- For the proxy: an API key or OAuth session for at least one provider (Anthropic, Z.ai, DeepSeek, OpenAI, Codex, or MiniMax)
- For the collector: a hub to send to, and OpenCode, Claude Code or Codex usage on the machine

## Build & run

```sh
# Build everything
cargo build --workspace

# Run the proxy
cargo run -p hub
# Then point your tool at it:
ANTHROPIC_BASE_URL=http://127.0.0.1:8787 claude --print "hi"

# Run the proxy admin TUI (proxy must be running)
cargo run -p hub-tui

# Send local usage to the hub (config: ~/.config/llm-hub/collector.toml)
cargo run -p collector
```

Release binaries: `target/release/llm-hub`, `target/release/llm-hub-tui`, and `target/release/llm-hub-collector` after `cargo build --release --workspace`.

## Deploying to a VPS

`deploy/` holds the production stack: Caddy with automatic HTTPS for your domain, the hub,
Postgres and daily backups, pulling multi-arch images from GHCR. See
[`docs/deploy-vps.md`](docs/deploy-vps.md) for setup, the one-time import from cli-router,
upgrades and restores.

## Task runner

The project uses [mise](https://mise.jdx.dev/) for development, install, and Docker tasks:

```bash
mise run local:docker:up     # Dev stack in Docker (dev Postgres, hot reload) — http://127.0.0.1:8788/ui/
mise run local:docker:down   # Stop the dev stack
mise run dev:hub-tui         # Run hub-tui against the dev proxy
mise run dev:import          # Import the prod SQLite DBs into the dev Postgres
mise run dev:reset           # Delete the dev Postgres volume and re-import
mise run prod:docker:up      # Start the prod stack (Caddy + proxy) — http://127.0.0.1:8787/ui/
mise run prod:docker:status  # Show prod stack status
mise run prod:docker:logs    # Tail prod stack logs
mise run prod:apps:install   # Install hub-tui and collector into ~/.cargo/bin
mise run prod:deploy         # Install the TUIs, then start the prod stack
```

Migrating from the old LaunchAgent/systemd service: run `mise run prod:service:uninstall`, then `mise run prod:docker:up`.

Run `mise tasks` for the full list.

## Architecture

The workspace has five crates:

```
crates/
├── shared/            ← library: domain types and adapters used by all apps
├── hub-api/           ← library: shared DTOs for the proxy admin API
├── collector/         ← usage collector binary (llm-hub-collector)
├── hub/               ← HTTP proxy binary (llm-hub)
└── hub-tui/           ← admin TUI binary (llm-hub-tui)
```

Inside each app, four concentric rings — dependencies point strictly inward:

```
frameworks → adapters → application → domain
```

| Layer            | Responsibility                                                  |
|------------------|-----------------------------------------------------------------|
| **Domain**       | Entities, value objects, pure domain services                   |
| **Application**  | Use cases, port traits, DTOs                                    |
| **Adapters**     | Gateways (SQLite, HTTP, filesystem), presenters, view models    |
| **Frameworks**   | Driver layer (axum router / ratatui renderer + event loop)      |

Two enforcement levels:

- **Cargo-level** between shared libraries and the apps: the compiler refuses any `collector → hub` or `hub → collector` import.
- **Module-level** within each app: ring boundaries are convention-enforced and verified in code review.

See `.claude/CLAUDE.md` and `docs/superpowers/specs/` for design details.

## Tests

```sh
cargo test --workspace
cargo clippy --workspace -- -D warnings
cargo coverage          # summary (requires `cargo install cargo-llvm-cov`)
cargo coverage-html     # HTML report
```

## License

All rights reserved.
