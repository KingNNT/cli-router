# llm-hub Phase 2 — Postgres Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The hub server stores everything (config, request log, pricing) in one Postgres database via `sqlx`, with credential secrets encrypted at rest, a one-shot `import-sqlite` subcommand, and a dev stack that runs Postgres.

**Architecture:** Storage ports become async (`#[async_trait]`) and get `Pg*` adapters plus `InMemory*` adapters; the in-memory ones keep `cargo test --workspace` (and the pre-commit hook) DB-free, and `#[sqlx::test]` tests behind the `pg-tests` feature cover the SQL. The SQLite storage of the hub (schema runner, legacy migration, `DbConfigRepository`, `SqliteRequestLogRepository`) is deleted; `rusqlite` stays in the hub only for the importer. Pricing lives in Postgres and is served to the hot path from an in-memory snapshot, so the shared sync `PricingRepository` port is unchanged.

**Tech Stack:** Rust 2024, `sqlx` 0.8 (postgres, runtime-tokio, tls-rustls, macros, migrate, chrono, json), `aes-gcm` 0.10, Postgres 17, Docker Compose, mise, bun (web settings page).

**Spec:** `docs/superpowers/specs/2026-12-19-llm-hub-design.md` (sections Storage, Secrets at rest, Importer, Testing, Cutover; phase 2 of Delivery phases).

## Global Constraints

- One Postgres database; migrations are plain `.sql` files in `crates/hub/migrations/`, run by `sqlx::migrate!` at startup **before the HTTP listener opens**.
- Timestamps are `timestamptz` in Postgres; domain types keep epoch-ms `i64`; adapters convert. USD cost is `numeric(18,8)`.
- Pricing table keeps the `data-shape.md` columns and the two-key lookup invariant.
- Config shape is kept: `credentials`, `models` (`targets` as `jsonb`), `settings`, `quota_rules`.
- Secrets (`auth_api_key`, `auth_bearer`, `auth_access_token`, `auth_refresh_token`) are AES-256-GCM with a per-value random nonce, stored as `bytea`; key from `LLM_HUB_MASTER_KEY` (32 bytes, base64). Decryption only in the Postgres config adapter. The hub refuses to start without the key.
- Connection string comes from `DATABASE_URL`. No other new env vars except `LLM_HUB_MASTER_KEY`.
- `cargo test --workspace` stays DB-free. Postgres tests use `#[sqlx::test]` behind the `pg-tests` cargo feature of `crates/hub`; `.sqlx/` offline query data is committed; the workspace builds with `SQLX_OFFLINE=true`.
- Routing, translation, providers, thinking and quota behaviour do not change. Wire contract of `/v1/*` does not change.
- Auth/RBAC is phase 3: no `users`/`api_keys` tables yet; `requests.user_id` and `requests.api_key_id` are nullable `bigint` with no foreign key.
- The running cli-router prod stack is left untouched (spec Cutover). Keep-list from phase 1 still holds (data dir `~/.local/share/cli-router`, compose project names, `x-cli-router-*` headers, `owned_by`).
- Ring rules (`.claude/rules/module-boundaries.md`), one error enum per ring, no `anyhow`, new dependencies only with a reason (`sqlx`, `aes-gcm` are the reasons of this phase).

## Review Focus

1. **Rebuilding the old prod stack from this branch.** `mise run prod:docker:up` on phase-2 code would replace the working SQLite container with a hub that has no Postgres or master key. Expected: the task refuses before touching any container when `LLM_HUB_MASTER_KEY` or `DATABASE_URL` is missing from the environment. Pinned in Task 9.
2. **A config write racing a token refresh** once `save` is async (the std `RwLock` can no longer be held across it). Expected: writers stay serialized; a refresh never overwrites an admin edit made between its read and its write. Pinned in Task 3 (`config_writes_are_serialized`).
3. **Wrong or missing master key against an existing database.** Expected: startup fails with a clear "cannot decrypt credential '<name>'" error; it never starts with empty secrets and never overwrites stored ciphertext. Pinned in Task 4.
4. **Importer run twice or against a used database.** Expected: refuses with the name of the first non-empty table and writes nothing. Pinned in Task 8.
5. **Daily usage buckets on a UTC server.** Expected: days are bucketed in the hub's configured zone (`TZ`, default `UTC`), matching what the SQLite `localtime` did on the user's Mac when `TZ` is set to the user's zone. Pinned in Task 5 (`summarize_buckets_days_in_configured_zone`).

---

## File structure

| path | responsibility |
|---|---|
| `crates/hub/migrations/0001_init.sql` | settings, credentials, models, quota_rules, requests, pricing |
| `crates/hub/src/adapters/storage/pg/mod.rs` | `connect`, `migrate`, `PgSettings` (session `TimeZone`) |
| `crates/hub/src/adapters/storage/pg/config.rs` | `PgConfigRepository` |
| `crates/hub/src/adapters/storage/pg/request_log.rs` | `PgRequestLog` (writer + reader) |
| `crates/hub/src/adapters/storage/pg/pricing.rs` | `PgPricingStore` |
| `crates/hub/src/adapters/storage/secrets.rs` | `SecretBox` |
| `crates/hub/src/adapters/storage/memory.rs` | `InMemoryConfigRepository`, `InMemoryRequestLog` |
| `crates/hub/src/adapters/storage/async_request_log.rs` | queue now drains into the async writer |
| `crates/hub/src/adapters/pricing.rs` | `PricingSnapshot`, `run_pricing_sync` |
| `crates/hub/src/adapters/import_sqlite.rs` | importer (only user of `rusqlite` in the hub) |
| `crates/hub/src/application/config_gate.rs` | `ConfigGate` (serializes config writers) |
| `crates/shared/src/application/ports/pricing_source.rs`, `crates/shared/src/adapters/gateways/http/litellm_pricing_source.rs` | moved from collector |
| deleted | `adapters/storage/{schema,legacy_migration,db_config,sqlite_request_log}.rs`, `tests/model_list_migration.rs` |

---

### Task 1: Postgres foundation — dependencies, migration, pool, dev Postgres, `test:pg`

**Files:**
- Modify: `Cargo.toml` (workspace deps), `crates/hub/Cargo.toml` (deps, `[features] pg-tests = []`), `.cargo/config.toml` (`[env] SQLX_OFFLINE = "true"`)
- Create: `crates/hub/migrations/0001_init.sql`, `crates/hub/src/adapters/storage/pg/mod.rs`, `crates/hub/tests/pg_migrations.rs`, `mise/tasks/test/pg`, `mise/tasks/db/prepare`
- Modify: `docker-compose.override.yml` (dev `postgres` service), `.docker/compose/ports/postgres.yml` (new, `127.0.0.1:${HOST_MACHINE_POSTGRES_PORT}:5432`), `mise.toml` (`HOST_MACHINE_POSTGRES_PORT=5433`, `DEV_DATABASE_URL=postgres://llm_hub:llm_hub@127.0.0.1:5433/llm_hub`), `mise/tasks/tests/test_docker_layout.sh`

**Interfaces:**
- Produces: `pub async fn connect(url: &str) -> Result<PgPool, sqlx::Error>` (max 10 connections, `after_connect` sets `SET TIME ZONE '<TZ env or UTC>'`); `pub async fn migrate(pool: &PgPool) -> Result<(), sqlx::migrate::MigrateError>` (`sqlx::migrate!("./migrations")`); `pub fn configured_time_zone() -> String`.
- Schema (exact): `settings(key text pk, value text not null)`; `credentials(position int not null, name text unique not null, kind text, mode text default 'enabled', base_url text, openai_base_url text, format_mode text default 'both', thinking_mode text default 'split_only', max_concurrent int, sanitize_empty_tools bool default false, auth_type text not null, auth_api_key bytea, auth_bearer bytea, auth_access_token bytea, auth_refresh_token bytea, auth_expires_at timestamptz)`; `models(position int not null, name text unique not null, strategy text default 'failover', targets jsonb not null)`; `quota_rules(id bigserial pk, provider text, "window" text, max_requests bigint, max_input_tokens bigint, max_output_tokens bigint, warn_pct int default 80)`; `requests(id text pk, user_id bigint null, api_key_id bigint null, provider text, model text, upstream_model text, status text, started_at timestamptz not null, finished_at timestamptz, error_message text, input_tokens bigint, output_tokens bigint, cache_read_tokens bigint, cache_creation_tokens bigint, cost_usd numeric(18,8), translation_direction text)` with indexes `(started_at desc)`, `(provider, started_at)`, `(model)`; `pricing(lookup_key text pk, model_id text not null, provider_id text not null, input_per_token double precision not null, output_per_token double precision not null, cache_read_per_token double precision, cache_write_per_token double precision, last_synced_at date not null)` + index on `model_id`. Column set of `credentials`/`requests` mirrors the final SQLite shape (`schema.rs` V17/V18 and V1+ALTERs).

- [ ] **Step 1: Write the failing test** `crates/hub/tests/pg_migrations.rs`, whole file under `#![cfg(feature = "pg-tests")]`:

```rust
#[sqlx::test(migrations = "./migrations")]
async fn migrations_create_every_table(pool: sqlx::PgPool) {
    let tables: Vec<String> = sqlx::query_scalar(
        "select table_name::text from information_schema.tables where table_schema='public' order by 1")
        .fetch_all(&pool).await.unwrap();
    for t in ["credentials","models","pricing","quota_rules","requests","settings"] {
        assert!(tables.iter().any(|x| x == t), "missing {t}");
    }
}
```

Also add to `test_docker_layout.sh`: dev override has a `postgres` service on image `postgres:17`, with a healthcheck, and the ports file `postgres.yml` binds `127.0.0.1`.

- [ ] **Step 2: Run to verify it fails** — `mise run test:pg` → FAIL (task/feature missing); `bash mise/tasks/tests/test_docker_layout.sh` → the new assertions FAIL.
- [ ] **Step 3: Implement** the deps, migration, `pg/mod.rs`, compose service (`POSTGRES_USER/PASSWORD/DB=llm_hub`, named volume `pg-data-dev`, `pg_isready` healthcheck), `mise/tasks/test/pg` (`docker compose … up -d --wait postgres`, then `DATABASE_URL=$DEV_DATABASE_URL SQLX_OFFLINE=false cargo test -p hub --features pg-tests`), `mise/tasks/db/prepare` (`cargo sqlx prepare --workspace -- --all-targets --features pg-tests` against the dev DB; needs `cargo install sqlx-cli --no-default-features --features postgres,rustls`).
- [ ] **Step 4: Verify** — `mise run test:pg` → `migrations_create_every_table ... ok`; `mise run test` → 0 failed; `cargo test --workspace` (no DB) → green.
- [ ] **Step 5: Commit** — `feat(hub): add postgres schema, pool and pg test harness`

### Task 2: `SecretBox` — AES-256-GCM for credential secrets

**Files:** Create `crates/hub/src/adapters/storage/secrets.rs` (unit tests inline); add `aes-gcm = "0.10"` to hub deps; `AdapterError`-style error enum `SecretError { BadKey(String), Decrypt }` in the same file.

**Interfaces:**
- Produces: `pub struct SecretBox`; `SecretBox::from_base64(key_b64: &str) -> Result<SecretBox, SecretError>` (exactly 32 decoded bytes, else `BadKey`); `SecretBox::from_env() -> Result<SecretBox, SecretError>` (reads `LLM_HUB_MASTER_KEY`; missing → `BadKey("LLM_HUB_MASTER_KEY is not set")`); `fn seal(&self, plaintext: &str) -> Vec<u8>` (12-byte random nonce ‖ ciphertext+tag); `fn open(&self, sealed: &[u8]) -> Result<String, SecretError>`.

- [ ] **Step 1: Failing tests:** `seal_then_open_round_trips` ("sk-ant-x"); `same_plaintext_seals_differently` (two seals differ); `open_with_other_key_fails` (→ `Err(SecretError::Decrypt)`); `tampered_ciphertext_fails`; `short_key_is_rejected` (16-byte key → `BadKey`); `truncated_input_fails` (`open(&[1,2,3])` → `Decrypt`, no panic).
- [ ] **Step 2:** `cargo test -p hub secrets::` → FAIL (module missing).
- [ ] **Step 3: Implement** with `aes_gcm::Aes256Gcm`, nonce from `OsRng`.
- [ ] **Step 4:** `cargo test -p hub secrets::` → 6 passed.
- [ ] **Step 5: Commit** — `feat(hub): encrypt credential secrets with aes-256-gcm`

### Task 3: Async `ConfigRepository`, `ConfigGate`, `InMemoryConfigRepository`

**Files:**
- Modify: `crates/hub/src/application/ports/config.rs`, `application/use_cases/admin.rs`, `adapters/providers/token_refresh.rs`, `frameworks/` admin handler glue, `main.rs`, `adapters/storage/db_config.rs` (interim: `async fn` bodies wrap the existing sync code; deleted in Task 7)
- Create: `crates/hub/src/application/config_gate.rs`, `crates/hub/src/adapters/storage/memory.rs`
- Modify tests: `tests/common/mod.rs` and every test that builds a `DbConfigRepository` → `InMemoryConfigRepository`

**Interfaces:**
- Produces: `#[async_trait] pub trait ConfigRepository: Send + Sync { async fn load(&self) -> Result<Config, ConfigError>; async fn save(&self, config: &Config) -> Result<(), ConfigError>; }`.
- Produces: `pub struct ConfigGate(tokio::sync::Mutex<()>)`, `ConfigGate::new()`, `async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()>`. Every config writer (all admin config use cases, OAuth/Muse completes, `token_refresh`) takes the gate for the whole read → modify → `save().await` → `live.reload` → write-back. The std `RwLock<Config>` guard is never held across an `.await`: writers clone the config under a short read guard, save, then take a short write guard to install it.
- Produces: `InMemoryConfigRepository::new(initial: Config)`, `InMemoryConfigRepository::saved(&self) -> Option<Config>` (last saved value, for tests).
- Use cases whose `execute` calls `save` become `async fn execute`; handlers `.await` them.

- [ ] **Step 1: Failing test** in `admin.rs` tests: `config_writes_are_serialized` — two concurrent `PatchConfig::execute` calls (different fields) against an `InMemoryConfigRepository` whose `save` sleeps 20 ms; assert the final saved config contains **both** edits. Plus `in_memory_config_round_trips` in `memory.rs`.
- [ ] **Step 2:** `cargo test -p hub config_writes_are_serialized` → FAIL to compile (async trait / types missing).
- [ ] **Step 3: Implement** the async port, gate, in-memory repo, use-case/handler/test-harness changes.
- [ ] **Step 4:** `cargo test --workspace` → all green, 0 failed; `cargo clippy --workspace --all-targets -- -D warnings` → clean.
- [ ] **Step 5: Commit** — `refactor(hub)!: make the config repository async and gate config writes`

### Task 4: `PgConfigRepository` with encrypted secrets

**Files:** Create `crates/hub/src/adapters/storage/pg/config.rs`; tests in `crates/hub/tests/pg_config.rs` (`#![cfg(feature = "pg-tests")]`).

**Interfaces:**
- Consumes: `SecretBox` (Task 2), `ConfigRepository` (Task 3), `connect`/`migrate` (Task 1).
- Produces: `PgConfigRepository::new(pool: PgPool, secrets: Arc<SecretBox>)`. `load` maps the same settings keys as today's `DbConfigRepository` (`port`, `affinity_enabled`, `affinity_headers`, `num_retries`, `request_timeout_secs`) with the same defaults; `save` replaces settings, credentials, models, quota_rules in one transaction (same delete-then-insert semantics as today). A secret that fails to decrypt → `ConfigError::Validation("cannot decrypt credential '<name>': wrong LLM_HUB_MASTER_KEY?")`.

- [ ] **Step 1: Failing tests:** `save_then_load_round_trips` (port over the case from `db_config.rs` test `save_then_load_round_trips`: every credential auth kind, model targets with thinking/format, quota rules, router settings); `secrets_are_not_stored_in_plaintext` (after save, `select auth_api_key from credentials` bytes do not contain `"sk-secret"`); `load_with_wrong_key_names_the_credential` (save with key A, load with key B → error string contains the credential name, and the stored bytes are unchanged); `load_returns_defaults_when_empty`.
- [ ] **Step 2:** `mise run test:pg` → FAIL (adapter missing).
- [ ] **Step 3: Implement** with `sqlx::query!` macros; run `mise run db:prepare` to refresh `.sqlx/`.
- [ ] **Step 4:** `mise run test:pg` → pg_config 4 passed; `cargo test --workspace` (offline) → green.
- [ ] **Step 5: Commit** — `feat(hub): store config in postgres with encrypted secrets` (include `.sqlx/`)

### Task 5: Async request log — writer port, reader port, in-memory and Pg adapters

**Files:**
- Modify: `application/ports/request_log.rs`, `ports/request_log_read.rs`, `adapters/storage/async_request_log.rs`, `adapters/metrics.rs`, `application/use_cases/{admin,handle_messages}.rs`, `main.rs` (sweeper, quota seed), `domain/request_log.rs` (`RequestStart.user_id: Option<i64>`), interim async wrappers on `sqlite_request_log.rs`
- Create: `crates/hub/src/adapters/storage/pg/request_log.rs`, `crates/hub/tests/pg_request_log.rs`; extend `adapters/storage/memory.rs`

**Interfaces:**
- `RequestLogPort` **stays synchronous** — it is the hot-path, fire-and-forget sink called from stream completion where no `.await` is possible; `AsyncRequestLog` implements it by enqueueing. *(Plan ruling against "ports become async": the DB-facing part moves to the new async port below; the name keeps its meaning.)* `sweep_stale` moves off it.
- Produces: `#[async_trait] pub trait RequestLogWriter: Send + Sync { async fn insert_started(&self, s: &RequestStart) -> Result<(), ProxyError>; async fn complete(&self, id: &str, finished_at: i64, u: &RequestUsage) -> Result<(), ProxyError>; async fn fail(&self, id: &str, finished_at: i64, error_message: &str, u: &RequestUsage) -> Result<(), ProxyError>; async fn sweep_stale(&self, cutoff_ms: i64) -> Result<u64, ProxyError>; }`. `AsyncRequestLog::spawn(writer: Arc<dyn RequestLogWriter>, capacity: usize)` drains into it.
- `RequestLogReadPort`: every method becomes `async fn`, same names/args/returns. Use cases calling it become async.
- Produces: `InMemoryRequestLog::new()` implementing both `RequestLogWriter` and `RequestLogReadPort` (rows in a `Mutex<Vec<…>>`; aggregates computed in Rust, days bucketed in UTC). `PgRequestLog::new(pool: PgPool, time_zone: String)` implementing both, with SQL equivalent to `sqlite_request_log.rs` (`date(... 'localtime')` → `(started_at at time zone $tz)::date`; every `SUM` wrapped in `COALESCE`; ms ↔ `timestamptz` via `to_timestamp($1::float8 / 1000)` and `(extract(epoch from x) * 1000)::bigint`).
- `HandleMessages::new(..., user_id: Option<i64>, ...)`; `main.rs` passes `None` (phase 3 fills it).

- [ ] **Step 1: Failing tests.** Port every test of `sqlite_request_log.rs` to `tests/pg_request_log.rs` against `PgRequestLog` (same names, same assertions). Add `summarize_buckets_days_in_configured_zone`: a row at `2026-03-01T23:30:00Z` with `time_zone = "Asia/Ho_Chi_Minh"` lands in day `2026-03-02`, and with `"UTC"` in `2026-03-01`. Add `in_memory_log_complete_after_start_updates_row` and `in_memory_log_summarize_totals` in `memory.rs`.
- [ ] **Step 2:** `cargo test -p hub in_memory_log` and `mise run test:pg` → FAIL.
- [ ] **Step 3: Implement**; switch `tests/common/mod.rs` and the other integration tests to `InMemoryRequestLog`; `mise run db:prepare`.
- [ ] **Step 4:** `cargo test --workspace` → green; `mise run test:pg` → all pg tests pass; clippy clean.
- [ ] **Step 5: Commit** — `feat(hub)!: async request log with postgres and in-memory adapters`

### Task 6: Pricing in Postgres, served from a snapshot, synced on the server

**Files:**
- Move: `crates/collector/src/application/ports/pricing_source.rs` → `crates/shared/src/application/ports/pricing_source.rs`; `crates/collector/src/adapters/gateways/http/litellm_pricing_source.rs` → `crates/shared/src/adapters/gateways/http/litellm_pricing_source.rs` (collector imports from `shared`; `ureq` dep moves with it)
- Create: `crates/hub/src/adapters/storage/pg/pricing.rs`, `crates/hub/src/adapters/pricing.rs`, `crates/hub/tests/pg_pricing.rs`
- Modify: `main.rs`, `data-shape.md` pricing section (table now in Postgres on the server; collector keeps its local SQLite `pricing.db` until phase 5)

**Interfaces:**
- Produces: `PgPricingStore::new(pool)`, `async fn load_all(&self) -> Result<Vec<ModelPricing>, AdapterError>`, `async fn upsert_many(&self, rows: &[ModelPricing]) -> Result<usize, AdapterError>`, `async fn last_sync(&self) -> Result<Option<NaiveDate>, AdapterError>`. Two-key rows are produced by the source as today; the store writes them as given.
- Produces: `PricingSnapshot::new(rows: Vec<ModelPricing>)`, `fn replace(&self, rows: Vec<ModelPricing>)`; implements shared `PricingRepository` from memory (`find_many`, `list`, `last_sync` = max `last_synced_at`; `upsert_many` merges into memory). `main.rs` wraps it in `CompositePricingRepository` with the alias pricing exactly as today.
- Produces: `pub async fn run_pricing_sync(source: Arc<dyn PricingSource>, store: Arc<PgPricingStore>, snapshot: Arc<PricingSnapshot>, today: NaiveDate) -> Result<usize, String>` — fetch in `spawn_blocking`, upsert, `snapshot.replace(store.load_all())`. `main.rs` runs it at startup when `last_sync` is `None` or older than today, then every 24 h; failures are logged and keep the old snapshot.

- [ ] **Step 1: Failing tests:** `pg_pricing::upsert_then_load_all_keeps_two_keys` (raw + composed rows both come back); `pg_pricing::upsert_overwrites_same_key`; `pricing::snapshot_find_many_hits_both_keys` (unit); `pricing::failed_sync_keeps_old_snapshot` (unit, source returns `Err`, snapshot unchanged — store is a test double behind a small private trait or the function takes the store as `Arc<dyn PricingStore>`; pick the trait so the unit test needs no DB).
- [ ] **Step 2:** run → FAIL.
- [ ] **Step 3: Implement**; collector compiles against the moved types; `mise run db:prepare`.
- [ ] **Step 4:** `cargo test --workspace` → green (collector's `sync_pricing` tests still pass); `mise run test:pg` → green.
- [ ] **Step 5: Commit** — `feat(hub): keep pricing in postgres and sync it on the server`

### Task 7: Switch the server to Postgres; drop SQLite storage and DB-path settings

**Files:**
- Modify: `crates/hub/src/main.rs` (clap: default = serve; `DATABASE_URL` required; `SecretBox::from_env()?`; `connect` → `migrate` → repos → listener), `crates/hub/src/config.rs` (remove `proxy_db`, `pricing_db` and their defaults), `crates/hub-api/src/lib.rs` (remove the two `ConfigPayload` fields), `crates/hub-tui/src/{ui,validate,client,main}.rs`, `apps/web/src/routes/settings.tsx` + test, `apps/web/openapi.json`, `apps/web/src/api/schema.d.ts`
- Delete: `adapters/storage/{schema,legacy_migration,db_config,sqlite_request_log}.rs`, `tests/model_list_migration.rs`, the `rusqlite` usage in `tests/*` (all now on in-memory adapters)
- Modify: `crates/hub/Dockerfile` (no `--db`; dev CMD `cargo watch … run -p hub`), `docker-compose.yml` (`DATABASE_URL`, `LLM_HUB_MASTER_KEY` passed through; `postgres` service as in dev but without published port; `hub` `depends_on: postgres: condition: service_healthy`)

**Interfaces:**
- Consumes: everything above.
- Startup order (exact): parse args → tracing → `SecretBox::from_env()` (exit 1 with the message) → `connect(DATABASE_URL)` → `migrate` → `PgConfigRepository::load` → … → bind listener.

- [ ] **Step 1: Failing tests:** web `settings.test.tsx` — the form has no "Proxy DB"/"Pricing DB" fields and the PUT body has no `proxy_db`/`pricing_db` keys; hub-tui test that the settings view renders without DB rows; `openapi_snapshot` (regenerate with `UPDATE_OPENAPI_SNAPSHOT=1 cargo test -p hub --test openapi_snapshot`); `crates/hub/tests/startup.rs` `refuses_to_start_without_master_key` — run the built binary (`env!("CARGO_BIN_EXE_llm-hub")`) with `LLM_HUB_MASTER_KEY` unset and `DATABASE_URL=postgres://invalid`, assert non-zero exit and stderr contains `LLM_HUB_MASTER_KEY`.
- [ ] **Step 2:** run them → FAIL.
- [ ] **Step 3: Implement**; delete the SQLite storage files; `bun run gen:api`.
- [ ] **Step 4:** `cargo test --workspace` → green; `rg -n rusqlite crates/hub/src` → no output (the importer adds it back in Task 8); `cd apps/web && bun run check:api && bun run typecheck && bun run lint && bun run test` → green; `mise run test:pg` → green; `docker compose config -q` ok.
- [ ] **Step 5: Commit** — `feat(hub)!: run the server on postgres and drop sqlite storage` with a `BREAKING CHANGE:` footer (needs `DATABASE_URL` and `LLM_HUB_MASTER_KEY`; `proxy_db`/`pricing_db` settings removed).

### Task 8: `llm-hub import-sqlite`

**Files:** Create `crates/hub/src/adapters/import_sqlite.rs`, `crates/hub/tests/pg_import.rs` (fixtures: a SQLite file built in the test with the final V18 schema SQL copied into `crates/hub/tests/fixtures/sqlite_v18.sql`, and a `pricing.db` with the `data-shape.md` schema); modify `main.rs` (clap subcommand).

**Interfaces:**
- CLI (exact): `llm-hub import-sqlite --proxy-db <path> [--pricing-db <path>]`. Prints one summary line: `imported: <c> credentials, <m> models, <q> quota rules, <r> requests, <p> pricing rows`.
- Produces: `pub async fn import_sqlite(pool: &PgPool, secrets: &SecretBox, proxy_db: &Path, pricing_db: Option<&Path>) -> Result<ImportSummary, ImportError>`; `ImportSummary { credentials, models, quota_rules, requests, pricing: usize }`; `ImportError { NotEmpty(String /* table */), WrongSchemaVersion(i32), Sqlite(rusqlite::Error), Pg(sqlx::Error), Config(ConfigError) }`.
- Rules: opens SQLite read-only; requires `PRAGMA user_version = 18` (else `WrongSchemaVersion` — "upgrade it with the cli-router release first"); refuses if any of `settings, credentials, models, quota_rules, requests, pricing` has a row (first non-empty table named); config goes through `PgConfigRepository::save` (encrypts); `codex_auto` credentials are written as `openai_oauth` with no tokens and logged with a warning naming them (spec Codex auto-auth); requests copied with `user_id = NULL`, `api_key_id = NULL`, in batches of 1000 inside one transaction; ms → `timestamptz`.

- [ ] **Step 1: Failing tests:** `imports_config_requests_and_pricing` (counts match fixture; a credential's secret round-trips through `PgConfigRepository::load`; a request's `started_at` equals the fixture ms); `refuses_when_target_not_empty` (pre-insert one `settings` row → `NotEmpty("settings")`, `requests` count stays 0); `refuses_old_schema_version` (user_version 17 → `WrongSchemaVersion(17)`); `codex_auto_becomes_openai_oauth`.
- [ ] **Step 2:** `mise run test:pg` → FAIL.
- [ ] **Step 3: Implement**; `mise run db:prepare`.
- [ ] **Step 4:** `mise run test:pg` → green; `cargo test --workspace` → green.
- [ ] **Step 5: Commit** — `feat(hub): add the import-sqlite subcommand`

### Task 9: Dev workflow, prod guard and docs

**Files:** `mise/tasks/dev/init` → replaced by `mise/tasks/dev/import` (takes a `.backup` of the prod `proxy.db` from the running prod container as today's `dev:init` does, copies `pricing.db`, then `docker compose -p cli-router-dev run --rm proxy llm-hub import-sqlite …` against the dev Postgres); `mise/tasks/dev/reset` (stops the dev stack, removes the `pg-data-dev` volume after a `read -p` confirmation, re-runs `dev:import`); `mise/tasks/prod/docker/up` (guard); `mise/tasks/tests/test_docker_tasks.sh`; `.env.example` (`DATABASE_URL`, `LLM_HUB_MASTER_KEY` with `openssl rand -base64 32`); `CLAUDE.md` (Storage/Commands/mise/Live-DB sections: Postgres, `test:pg`, `db:prepare`, `dev:import`; live-DB rule kept only for the old prod stack); `.claude/rules/data-shape.md`; `docs/specs/provider-config.md` (config now in Postgres; DB-path settings gone).

**Interfaces:**
- `prod:docker:up` exits 1 with `error: phase-2 hub needs LLM_HUB_MASTER_KEY and DATABASE_URL; the running cli-router prod stack was left untouched` when either is unset, **before** any `docker compose` call.

- [ ] **Step 1: Failing tests** in `test_docker_tasks.sh` (docker stubbed as today): `prod:docker:up` without the two vars exits 1, prints the message, and the docker stub recorded no call; `dev:import` calls `import-sqlite --proxy-db … --pricing-db …` through compose project `cli-router-dev`; `dev:reset` without confirmation (`echo n |`) removes no volume.
- [ ] **Step 2:** `mise run test` → the new assertions FAIL.
- [ ] **Step 3: Implement** the tasks and docs.
- [ ] **Step 4:** `mise run test` → 0 failed; `mise tasks` lists `dev:import`, `dev:reset`, `test:pg`, `db:prepare`; `mise run local:docker:up` then `curl -s http://127.0.0.1:8788/admin/status` returns JSON (manual check; record the output in the ledger).
- [ ] **Step 5: Commit** — `build: run the dev stack on postgres and guard the old prod stack`
