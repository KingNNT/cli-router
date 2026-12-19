# llm-hub — design

## Intent

Turn cli-router — today a single-user localhost proxy with SQLite files, a
loopback-guarded admin API and a local usage TUI — into **llm-hub**: one
server on a VPS that routes LLM traffic, owns credentials and model config,
and collects usage from the user's machines.

The user is still the only person using it, but wants real accounts
(username + password), an RBAC model, and LiteLLM-style virtual API keys
whose permissions decide which models a key may call. The server must be
safe to expose on the internet.

This reverses a non-goal of
[2026-12-13-litellm-style-gateway-design.md](2026-12-13-litellm-style-gateway-design.md)
("virtual keys, budgets, multi-tenant features are out").

## Goals

- Rename the project and workspace to `llm-hub`.
- One PostgreSQL database for everything (config, request log, pricing,
  auth, collected usage), with versioned migrations.
- Username/password login for the web UI and the TUI. No self-registration.
- RBAC with the tables `roles`, `permissions`, `model_has_roles`,
  `model_has_permissions`, `role_has_permissions` (spatie/laravel-permission
  shape: the `model_has_*` tables are polymorphic over users and API keys).
- Virtual API keys owned by a user, each with its own roles/permissions,
  limited down to which models it may call.
- `analysis` becomes a local **collector** binary: it reads Claude Code,
  Codex and OpenCode usage on the machine it runs on and pushes it to the
  server. It no longer renders a TUI.
- `proxy-tui` becomes a thin client that logs in to the server.
- A careful Docker setup for a VPS: TLS, nothing but the reverse proxy
  exposed, backups, secrets outside the repo.
- Existing data in `proxy.db` (credentials, models, settings, quota rules,
  request history) and `pricing.db` can be carried over once.

## Non-goals

- Self-registration, password reset by email, SSO/OAuth login, 2FA.
- Per-key budgets, spend limits and rate limits (the schema must not block
  adding them later).
- Multiple organisations/teams, per-user credential isolation. Every
  credential and model is global; RBAC decides who may use or edit them.
- Horizontal scaling (several hub replicas). One `hub` container.
- Keeping SQLite as an alternative backend.
- Changing the routing, translation, provider and thinking behaviour.

## Anti-goals

- Provider secrets (API keys, OAuth tokens) readable in a DB dump or backup.
- A virtual key that can do more than the user who created it.
- Any admin/config endpoint reachable without authentication.
- Postgres or the hub port reachable from the internet directly.
- Breaking the clients' wire contract: Claude Code, Codex and OpenCode keep
  calling `/v1/messages`, `/v1/chat/completions`, `/v1/responses`,
  `/v1/models` exactly as today, only with a virtual key as their API key.

## Constraints

- Rust edition 2024 workspace, clean-architecture rings per app
  (`.claude/rules/module-boundaries.md`); one error enum per ring; no
  `anyhow`; new dependencies need a reason.
- The storage ports are synchronous today (`ConfigRepository`,
  `RequestLogPort`, `RequestLogReadPort`, `PricingRepository`, …) because
  `rusqlite` is. Postgres access is async.
- The web app is Vite + React + TanStack + shadcn, built with bun, typed
  from the committed OpenAPI snapshot (`apps/web/openapi.json`).
- The schema already has unused stubs: `users` (one row, `external_id =
  'local'`), `api_keys` (`key_hash`, `name`, `last_used_at`) and
  `requests.user_id` / `requests.api_key_id`.

## Approaches

**A. Evolve the existing workspace in place (chosen).** Rename crates,
replace the SQLite adapters with Postgres adapters behind the same ports,
add an auth ring. Routing, translation, providers, quota and the web UI are
reused as they are. Cost: the ports become async, a wide but mechanical
change.

**B. New repository, port pieces over.** Clean start, but re-does months of
provider quirks and tests, and loses history. Rejected: almost everything
worth keeping sits behind ports already.

**C. Keep SQLite on the server, add auth only.** Smallest change, but the
user explicitly wants Postgres with one DB, and a collector pushing from
several machines fits a server database better. Rejected.

Postgres access: **`sqlx`** (chosen) — async, Postgres-native, built-in
migrations (`sqlx::migrate!`), compile-checked queries with an offline cache
for CI. `tokio-postgres` + a hand-rolled migrator was the alternative; more
code for no gain. ORMs (diesel, sea-orm) bring more surface than needed.

The user handed the "how" to the builder's proposal; the choices above were
made on their behalf.

## Design

### Workspace and naming

| today | llm-hub | binary |
|---|---|---|
| `crates/proxy` | `crates/hub` | `llm-hub` (server) |
| `crates/proxy-admin-api` | `crates/hub-api` | — (DTOs) |
| `crates/proxy-tui` | `crates/hub-tui` | `llm-hub-tui` |
| `crates/analysis` | `crates/collector` | `llm-hub-collector` |
| `crates/shared` | `crates/shared` | — |
| `apps/web` | `apps/web` | — |

Rename the GitHub repository is the user's decision; the plan only renames
code, docs (`CLAUDE.md`, rules, mise tasks) and Docker names.

### Storage

- One Postgres database. Migrations live in `crates/hub/migrations/` as
  plain `.sql` files run by `sqlx::migrate!` at startup, before the HTTP
  listener opens. The hand-rolled `PRAGMA user_version` runner and the
  legacy SQLite migrations are deleted (the importer below reads the final
  SQLite shape only).
- Storage ports become `async` (`#[async_trait]`), use cases that call them
  become async. Ports keep their names and meaning; adapters are renamed
  `Pg*` (`PgConfigRepository`, `PgRequestLog`, `PgPricingRepository`, …).
- Timestamps: `timestamptz` in Postgres; domain types keep epoch-ms `i64`,
  the adapters convert. Money: `numeric(18,8)` for USD cost.
- Pricing moves into the same database (table `pricing`, same columns and
  the two-key lookup invariant from `data-shape.md`); pricing sync runs on
  the server. `data-shape.md` is updated accordingly.
- Config keeps its current shape (`credentials`, `models` with JSON
  `targets` as `jsonb`, `settings`, `quota_rules`).

### Secrets at rest

Credential secrets (`auth_api_key`, `auth_bearer`, `auth_access_token`,
`auth_refresh_token`) are encrypted with AES-256-GCM using a master key from
`LLM_HUB_MASTER_KEY` (32 bytes, base64), with a per-value random nonce, and
stored as `bytea`. Decryption happens only in the Postgres config adapter.
The hub refuses to start without the key. Admin API responses keep masking
secrets as they do today. Key rotation is out of scope (a re-encrypt command
can come later).

### Auth and RBAC

Tables (Postgres):

- `users (id, username unique, password_hash, is_active, created_at, last_login_at)`
- `api_keys (id, user_id → users, name, prefix, key_hash unique, created_at, last_used_at, expires_at null, revoked_at null)`
- `roles (id, name unique)`, `permissions (id, name unique)`
- `role_has_permissions (role_id, permission_id)`
- `model_has_roles (role_id, model_type, model_id)`
- `model_has_permissions (permission_id, model_type, model_id)` —
  `model_type` is `'user'` or `'api_key'`.
- `sessions (id, user_id, token_hash, created_at, expires_at, last_seen_at)`

Passwords: argon2id. Keys: `sk-hub-` + 32 random bytes base62; stored as
SHA-256 hash, shown once at creation; `prefix` (first 8 chars) kept for
display. Sessions: random 32-byte token in an `HttpOnly; Secure;
SameSite=Strict` cookie for the web, the same token as a bearer for the
TUI; stored hashed; 30-day sliding expiry.

Effective permissions of a subject = direct permissions ∪ permissions of
its roles. Resolved per request and cached in memory for a short time
(invalidated on any RBAC write).

**Permission catalogue** (seeded by migration):

| permission | grants |
|---|---|
| `llm.invoke:<glob>` | call `/v1/messages`, `/v1/chat/completions`, `/v1/responses`, `/v1/messages/count_tokens` for a requested model name matching `<glob>` |
| `usage.ingest` | `POST /v1/usage/ingest` (collector) |
| `usage.read` | usage, requests and collected usage views (own rows) |
| `usage.read_all` | every user's rows, plus the provider account and quota views (`/admin/account/usage`, `/admin/quota/status`), which show shared balances |
| `credentials.read` / `credentials.write` | credential list / CRUD, tests, OAuth flows |
| `models.read` / `models.write` | model list / edit |
| `settings.write` | `/admin/settings`, quota rules |
| `keys.manage` | create/revoke the caller's own API keys |
| `users.manage` | users, roles, permissions |

`llm.invoke:<glob>` uses the same glob syntax as `models[]` and is matched
against the **full requested model string**, so `glm-*` does not allow
`zai/glm-4.7`; `zai/*` does. `llm.invoke:*` allows everything. A request
whose model matches no granted pattern gets **403** before routing.
`GET /v1/models` lists only the models the caller may invoke. Concrete
`llm.invoke:…` rows are created on demand when a key or role is given one.

Seed: role `admin` with every permission (including `llm.invoke:*`). The
first user is created from `LLM_HUB_ADMIN_USERNAME` /
`LLM_HUB_ADMIN_PASSWORD` when the `users` table is empty, and given
`admin`. Later users are created by an admin in the web UI.

**Key creation rule:** every permission given to a key must be held by its
owner; a key's `llm.invoke` globs must each be covered by one of the
owner's (`*` covers all; otherwise exact string match of the glob). Roles
given to a key are checked the same way through their permissions.

**Who authenticates how:**

| route | credential |
|---|---|
| `/v1/*` (LLM, models) | virtual key in `x-api-key` or `Authorization: Bearer` |
| `/v1/usage/ingest` | virtual key with `usage.ingest` |
| `/admin/*`, `/auth/*` | session (cookie or bearer); each route checks its permission |
| `/metrics` | session with `usage.read`, or disabled (setting) |
| `/healthz` | none |

The loopback `host_guard` is removed. Login (`POST /auth/login`) is rate
limited per IP and per username (in memory). `POST /auth/logout`, `GET
/auth/me`.

Request log rows record `user_id` and `api_key_id` of the key used; the web
Requests/Usage views gain a per-key filter.

The client's own Anthropic/OpenAI credentials are never forwarded: the
`passthrough` auth type is removed (the incoming header is now the virtual
key). Checked 2026-12-19: the current prod config has no `passthrough` (or
`codex_auto`) credential — 3 `anthropic_oauth`, 5 `bearer` — so nothing in
use breaks.

`usage.read` shows the caller's own requests and collected usage (rows of
their user and their keys). A separate `usage.read_all` (held by `admin`)
lifts the filter. *(Builder's call.)*

### Codex auto-auth

`AuthConfig::CodexAuto` reads `~/.codex/auth.json` on the server's disk,
which a VPS does not have. It is removed; the importer converts such a
credential to `OpenAiOAuth` with no tokens and flags it, so the user re-runs
the existing OpenAI OAuth flow in the web UI.

### Collector (`crates/collector`)

- Keeps the three read-only readers (OpenCode SQLite v1/v2, Claude Code
  JSONL, Codex rollout JSONL) and the `data-shape.md` invariants. Drops the
  TUI, pricing sync and dashboard use cases (pricing and dashboards now live
  on the server and web).
- Config file `~/.config/llm-hub/collector.toml`: `server_url`, `api_key`,
  `machine_name`, optional source paths. Interactive by design is kept: the
  binary is run by hand or by a scheduler (launchd/systemd timer examples in
  docs); no daemon mode in this spec.
- Each run sends usage rows since the last acknowledged watermark per
  source, in batches, to `POST /v1/usage/ingest`. A row's identity is
  `(machine_name, source, source_message_id)`; the server upserts on it, so
  re-sending is harmless. The watermark is stored locally only after the
  server acknowledges the batch.
- Ingested rows go to a `collected_usage` table (machine, source, session,
  project path, model, provider, token breakdown, source-reported cost,
  timestamp). The web gets a "Local usage" view that prices them with the
  server's pricing table, replacing the analysis TUI dashboard.

### TUI (`crates/hub-tui`)

Adds a login screen (server URL, username, password); stores the session
token in `~/.config/llm-hub/tui.toml` with `0600` permissions; everything
else talks to the same admin API as today.

### Web

Adds Login, API Keys (create with roles/permissions/model globs, show-once
secret, revoke), Users & Roles, and Local usage pages; all other pages are
unchanged apart from auth handling (401 → login). The OpenAPI snapshot and
generated types are refreshed as today.

### Importer

`llm-hub import-sqlite --proxy-db <path> [--pricing-db <path>]` — a
subcommand of the server binary (the one argv exception, run once from
`docker compose run`). Copies credentials (encrypting secrets), models,
settings, quota rules, request history (attributed to the admin user, no
key) and pricing. Refuses to run unless the target tables are empty.
Idempotency beyond that is not required.

### Docker / VPS

- `docker-compose.yml` (prod): `postgres:17` (volume, no published port,
  healthcheck), `hub` (multi-stage build, non-root user, read-only root FS,
  healthcheck on `/healthz`, depends on healthy postgres), `caddy` (only
  service with ports 80/443; automatic Let's Encrypt for `LLM_HUB_DOMAIN`;
  serves the built web app at `/ui`, proxies the rest to `hub`; sets HSTS and
  standard security headers), `backup` (scheduled `pg_dump` to a volume,
  keeps N days).
- The user has a domain and wants Caddy as the edge doing HTTPS. Assumed
  *(builder's call)*: the domain's DNS record points straight at the VPS
  (no Cloudflare orange-cloud proxy — its ~100 s origin timeout would cut
  long streams; the deploy doc says so), and ports 80/443 are free on the
  VPS for Caddy.
- Images are built by GitHub Actions for `linux/amd64` and `linux/arm64`
  and pushed to GHCR; the VPS compose file pulls tagged images and never
  compiles Rust. *(Builder's call: works whatever the VPS size/arch.)*
- Backups stay on the VPS volume in this spec; an off-site copy is a
  follow-up. *(Builder's call; the deploy doc tells the user to copy the
  backup volume elsewhere until then.)*
- All services on an internal network; only `caddy` joins the public one.
- Secrets from a `.env` on the VPS (`POSTGRES_PASSWORD`,
  `LLM_HUB_MASTER_KEY`, admin bootstrap, domain); `.env.example` committed;
  `.env` git-ignored and gitleaks-covered.
- Streaming must survive Caddy: `flush_interval -1` on the proxy route and
  generous timeouts for long generations.
- Dev keeps the override pattern of today (Vite, hot reload, a dev Postgres
  with a published port on localhost only). mise tasks are renamed and the
  SQLite-specific ones (`dev:init` DB cloning, live-DB rule) are replaced by
  Postgres equivalents.

## Cutover

The current cli-router prod stack (SQLite, port 8787) keeps running,
untouched, until the VPS is live. Phases 2 and 3 run only in the dev stack
(dev Postgres, data imported from a copy of the prod DB taken with the
container `.backup` command or from the idle file). The one real import
happens once, on the VPS, at the end of phase 4: copy `proxy.db` and
`pricing.db` to the VPS, run `import-sqlite` against the empty prod
Postgres, point clients at the new URL with virtual keys, then stop the old
local stack. No local hub is kept afterwards, only dev. *(Builder's call.)*

## Testing

Postgres adapter tests use `#[sqlx::test]` against a dev Postgres and sit
behind a `pg-tests` cargo feature; `.sqlx/` offline query data is
committed so the workspace builds without a database. `cargo test
--workspace` (and so the pre-commit hook) stays DB-free; `mise run test:pg`
starts the dev Postgres and runs `cargo test --workspace --features
pg-tests`; CI runs both with a Postgres service. Existing SQLite adapter
tests are rewritten as Pg tests where the behaviour is still needed, else
deleted with the adapter. *(Builder's call.)*

## Delivery phases

Each phase is shippable and gets its own plan:

1. **Rename** crates, binaries, docs, Docker and mise names. No behaviour
   change.
2. **Postgres**: async ports, `Pg*` adapters, migrations, pricing moves in,
   secrets encryption, importer. Dev stack with Postgres.
3. **Auth & RBAC**: users, sessions, roles/permissions, virtual keys,
   model-scoped `llm.invoke`, removal of `host_guard`, `passthrough` and
   `CodexAuto`; web Login/Keys/Users pages; TUI login.
4. **Production Docker for a VPS** as above, plus a deploy doc.
5. **Collector**: strip the TUI, ingest endpoint, `collected_usage`, web
   Local usage view.

## Left to the builder

- Exact crate/module layout of the auth ring, table index choices, cache
  TTLs, batch sizes, argon2 parameters (use the crate defaults or OWASP
  values).
- Which `requests` columns get indexes for the per-key views.
- Whether the web Local usage view reuses existing chart components.
- Whether `/metrics` defaults to disabled or session-protected.
