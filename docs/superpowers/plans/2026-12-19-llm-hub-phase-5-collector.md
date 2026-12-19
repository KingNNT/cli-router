# llm-hub Phase 5 — Collector Ingest Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the local usage TUI into a collector that pushes per-message usage from OpenCode, Claude Code and Codex to the hub, which stores it, prices it, and shows it in a web "Local usage" view.

**Architecture:** The hub gains a `collected_usage` table behind a port with Postgres and in-memory adapters. `POST /v1/usage/ingest` takes a virtual key holding `usage.ingest`, prices each row with the server's pricing snapshot and upserts it on `(machine_name, source, source_message_id)`. `GET /admin/collected-usage/summary` returns totals per day, model and machine/source. The collector keeps its three read-only readers, now as per-message `UsageSource`s. It drops the TUI, dashboard and pricing sync, and becomes a one-shot binary: it reads `~/.config/llm-hub/collector.toml`, sends rows since a per-source watermark in batches, and stores the watermark only after the server acknowledges.

**Tech Stack:** Rust 2024 (axum, sqlx/Postgres, rusqlite, ureq, serde, toml), utoipa, Vite/React/TanStack Query (bun, vitest).

**Spec:** `docs/superpowers/specs/2026-12-19-llm-hub-design.md` (sections "Collector (`crates/collector`)", the permission table, "Phases" item 5).

## Global Constraints

- The readers stay read-only and keep the `.claude/rules/data-shape.md` invariants: OpenCode assistant-only rows (v1 `$.role`, v2 `m.type`), epoch-ms `$.time.created`, v1/v2 detection.
- A row's identity is `(machine_name, source, source_message_id)`. The server upserts on it, so sending a row again is harmless.
- The watermark is stored locally only after the server acknowledges the batch.
- `/v1/usage/ingest` needs a virtual key with `usage.ingest` (key permissions ∩ owner permissions, as for `llm.invoke`).
- Config file: `~/.config/llm-hub/collector.toml` with `server_url`, `api_key`, `machine_name`, and optional source paths. No daemon mode; scheduler examples (launchd, systemd timer) go in the docs.
- No CLI flag parsing (rust-style.md "Interactive vs. scripted").
- The web "Local usage" view prices rows with the server's pricing table.
- Per-ring error enums with thiserror; no anyhow.

## Review Focus

1. **The same message sent twice, or a batch retried after a timeout.** Expected: one row, not two, and no inflated totals. Pinned in Task 1 (`ingesting_the_same_identity_twice_keeps_one_row`, pg and memory).
2. **A Claude Code message written to the JSONL several times** (one line per content block, same `message.id`, same usage). Expected: counted once. Pinned in Task 3 (`claude_code_repeated_message_id_is_one_row`).
3. **The server down or the key wrong halfway through.** Expected: the watermark stays at the last acknowledged batch, and the next run resends the rest. Pinned in Task 4 (`a_failed_batch_does_not_advance_the_watermark`).
4. **A key without `usage.ingest`, or a key whose owner lost it.** Expected: 403, nothing written. Pinned in Task 2 (`ingest_needs_usage_ingest`).
5. **A row for a model with no pricing entry.** Expected: the source-reported cost is used, else 0. The row is still stored, and the summary does not show NaN. Pinned in Task 1 (`summary_falls_back_to_the_source_cost`).

---

### Task 1: `collected_usage` storage on the hub

**Files:**
- Create: `crates/hub/migrations/0003_collected_usage.sql`, `crates/hub/src/domain/collected_usage.rs`, `crates/hub/src/application/ports/collected_usage.rs`, `crates/hub/src/adapters/storage/pg/collected_usage.rs`, `crates/hub/src/adapters/storage/memory_collected_usage.rs`.
- Modify: the `mod.rs` files, `.sqlx/` (via `mise run db:prepare`).
- Test: in-module tests (memory) and `crates/hub/tests/pg_collected_usage.rs` (`pg-tests`).

**Interfaces:**
- Produces, in `domain::collected_usage`:
  - `pub enum UsageSourceKind { OpenCode, ClaudeCode, Codex }`. `as_str()` gives `"opencode" | "claude_code" | "codex"`, and `parse(&str) -> Option<Self>` goes the other way.
  - `pub struct CollectedRow`, with fields:
    - `machine_name: String`, `source: UsageSourceKind`, `source_message_id: String`
    - `session_id: String`, `project: String`, `model: String`, `provider: String`
    - `occurred_at_ms: i64`
    - `input_tokens: u64`, `output_tokens: u64`, `reasoning_tokens: u64`, `cache_read_tokens: u64`, `cache_write_tokens: u64`
    - `source_cost_usd: Option<f64>`, `cost_usd: Option<f64>`
  - `pub struct CollectedSummary { from_ms, to_ms, daily: Vec<CollectedTotal>, models: Vec<CollectedTotal>, machines: Vec<CollectedTotal> }`.
  - `pub struct CollectedTotal`: `key: String` (a date `YYYY-MM-DD`, a model, or `machine/source`), `messages: u64`, the five token sums, `cost_usd: f64`.
- Produces the port `CollectedUsagePort` (async_trait, `Send + Sync`):
  - `async fn upsert(&self, user_id: Option<i64>, rows: &[CollectedRow]) -> Result<usize, ProxyError>`
  - `async fn summarize(&self, from_ms: i64, to_ms: i64, user_id: Option<i64>) -> Result<CollectedSummary, ProxyError>`
  - `user_id: None` in `summarize` means all users.
  - A row's cost in a summary is `COALESCE(cost_usd, source_cost_usd, 0)`.
- Table `collected_usage`:
  - `id bigserial PK`, `user_id bigint REFERENCES users(id) ON DELETE SET NULL`
  - `machine_name`, `source` (text, CHECK in the three values), `source_message_id`, `session_id`, `project`, `model`, `provider`: all `text NOT NULL`
  - `occurred_at timestamptz NOT NULL`
  - five `bigint NOT NULL DEFAULT 0` token columns
  - `source_cost_usd float8`, `cost_usd float8`, `received_at timestamptz NOT NULL DEFAULT now()`
  - `UNIQUE (machine_name, source, source_message_id)`, index on `occurred_at`
  - Daily buckets use the same `time_zone` as `PgRequestLog`.

- [ ] Step 1: Memory adapter tests:
  - `ingesting_the_same_identity_twice_keeps_one_row`: the second upsert replaces tokens and cost.
  - `summary_groups_by_day_model_and_machine`
  - `summary_falls_back_to_the_source_cost`: a row with `cost_usd: None`, `source_cost_usd: Some(0.5)` adds 0.5; a row with both `None` adds 0.
  - `summary_scopes_to_one_user`
  
  Run `cargo test -p hub --lib collected_usage` and confirm it FAILS to compile.
- [ ] Step 2: Implement domain, port, memory adapter. Run the tests again: PASS.
- [ ] Step 3: Migration and Pg adapter (`INSERT … ON CONFLICT (machine_name, source, source_message_id) DO UPDATE SET …`, chunks of 500), then `mise run db:prepare`. The same four tests go in `tests/pg_collected_usage.rs`. Run `mise run test:pg -- --test pg_collected_usage`: PASS.
- [ ] Step 4: Commit `feat(hub): store collected usage rows`.

### Task 2: Ingest and summary endpoints

**Files:**
- Modify: `crates/hub-api/src/lib.rs` (DTOs), `crates/hub/src/application/use_cases/handle_messages.rs` (expose pricing), `crates/hub/src/frameworks/server.rs`, `crates/hub/src/frameworks/admin.rs` (or a new `frameworks/collected.rs`), `crates/hub/src/frameworks/openapi.rs`, `crates/hub/src/main.rs` (wiring, Pg vs memory like the request log), `crates/hub/tests/openapi.snapshot.json`, `apps/web/openapi.json`, `apps/web/src/api/schema.d.ts`.
- Test: `crates/hub/tests/collected_usage_api.rs` (in-memory stores, like the other router tests).

**Interfaces:**
- hub-api DTOs (serde + `utoipa::ToSchema` as the other DTOs do):
  - `IngestRequest { machine_name: String, rows: Vec<IngestRow> }`
  - `IngestRow`: `source`, `source_message_id`, `session_id`, `project`, `model`, `provider`, `occurred_at_ms: i64`, `input_tokens`, `output_tokens`, `reasoning_tokens`, `cache_read_tokens`, `cache_write_tokens: u64`, `source_cost_usd: Option<f64>`
  - `IngestResponse { accepted: usize }`
  - `CollectedUsageSummaryResponse` and `CollectedTotalItem`, mirroring the domain types.
- Pricing: `pub(crate) fn price_tokens(pricing: &Arc<dyn PricingRepository>, model: &str, input, output, cache_read, cache_write: u64) -> Option<f64>`, extracted from `compute_cost` (which then calls it). Ingest passes `output + reasoning` as output.
- `POST /v1/usage/ingest`:
  - Key auth layer, then the `usage.ingest` permission.
  - Rejects `rows.len() > 1000`, an empty `machine_name`, an unknown `source`, or an empty `source_message_id` with 400, writing nothing.
  - Stores the key owner's `user_id`. Responds 200 `IngestResponse`.
- `GET /admin/collected-usage/summary?from_ms&to_ms`:
  - Session auth plus `usage.read`. The scope is the caller's own rows unless they hold `usage.read_all`.
  - Defaults to the last 30 days.

- [ ] Step 1: Tests in `collected_usage_api.rs`:
  - `ingest_stores_priced_rows`: a model with pricing gets `cost_usd`.
  - `ingest_needs_usage_ingest`: a key with only `llm.invoke:*` gets 403, and the summary stays empty.
  - `ingest_rejects_a_bad_batch_whole`: one row with source `"cursor"` gives 400 and no rows stored.
  - `summary_shows_only_my_rows_without_read_all`
  - `summary_needs_a_session_not_a_key`: a key bearer gets 401.
  
  Run `cargo test -p hub --test collected_usage_api` and confirm it FAILS.
- [ ] Step 2: Implement. Run the tests until they PASS, then `UPDATE_OPENAPI_SNAPSHOT=1 cargo test -p hub --test openapi_snapshot`, copy the spec to `apps/web/openapi.json`, run `bun run gen:api`, and run `cargo test --workspace`: PASS.
- [ ] Step 3: Commit `feat(hub): add usage ingest and collected usage summary`.

### Task 3: Collector readers become per-message sources

**Files:**
- Create: `crates/collector/src/application/ports/usage_source.rs`, `crates/collector/src/domain.rs` (or `application/dto/collected.rs`) for `CollectedRow`.
- Modify: the three gateways (`sqlite/`, `claudecode/`, `codex/`).
- Delete: `tui/`, `adapters/presenters/`, `adapters/view_models/`, the dashboard/pricing use cases and DTOs, `jsonl_records.rs`, `dispatching_usage_repository.rs`, `application/test_support.rs`, `UsageRepository`, `PricingSource` and `LiteLlmPricingSource`. Deleted code goes with its tests.
- Modify: `crates/collector/Cargo.toml` (drop ratatui/crossterm; add `hub-api`, `ureq`, `toml`, `serde`), `tests/integration.rs`.

**Interfaces:**
- `pub struct CollectedRow`: `source: SourceKind`, `source_message_id`, `session_id`, `project`, `model`, `provider: String`, `occurred_at_ms: i64`, `tokens: TokenBreakdown` (shared), `source_cost_usd: Option<f64>`.
- `pub enum SourceKind { OpenCode, ClaudeCode, Codex }` with `as_str()` matching the hub's wire values.
- `pub trait UsageSource: Send + Sync { fn kind(&self) -> SourceKind; fn rows_since(&self, since_ms: i64) -> Result<Vec<CollectedRow>, ApplicationError>; }`
  - Returns rows with `occurred_at_ms >= since_ms`, sorted ascending by `occurred_at_ms`, then id.
- How each source maps:
  - **OpenCode:**
    - `source_message_id = m.id`, `session_id = m.session_id`, `project = COALESCE(s.directory, '')`
    - model and provider from the schema exprs
    - tokens from `$.tokens.{input,output,reasoning,cache.read,cache.write}`
    - `source_cost_usd = $.cost`; `occurred_at_ms = $.time.created`
    - assistant predicate always on
    - a missing table means an empty result, not an error (a machine without OpenCode)
  - **Claude Code:**
    - `source_message_id = message.id`, else the event `uuid`; `provider = "anthropic"`
    - the same message id seen again in the same pass keeps one row (the last)
    - `occurred_at_ms` from the RFC 3339 timestamp; walks subagent dirs as today
  - **Codex:**
    - `source_message_id = "{session_id}:{n}"`, where `n` is the 0-based ordinal of the emitted record in its rollout file (stable as the file grows, because emission is deterministic)
    - `provider = "openai"`

- [ ] Step 1: Port the existing reader tests to `rows_since` (same fixtures, now asserting rows), plus:
  - `claude_code_repeated_message_id_is_one_row`
  - `codex_ids_are_stable_when_the_file_grows`: parse 2 records, append 1, parse again; the first two ids are unchanged.
  - `opencode_v1_and_v2_rows_carry_message_ids`
  - `rows_since_excludes_older_rows`
  - `opencode_without_tables_is_empty`
  
  Run `cargo test -p collector` and confirm it FAILS.
- [ ] Step 2: Implement, delete the TUI/dashboard/pricing code, then `cargo test -p collector` and `cargo clippy -p collector --all-targets -- -D warnings`: PASS.
- [ ] Step 3: Commit `refactor(collector)!: read per-message usage rows and drop the TUI`.

### Task 4: Collector config, watermark and sync

**Files:**
- Create: `crates/collector/src/config.rs`, `src/state.rs`, `src/adapters/gateways/http/ingest_client.rs`, `src/application/use_cases/sync_usage.rs`.
- Rewrite: `src/main.rs`.
- Modify: `src/errors.rs`.

**Interfaces:**
- `Config { server_url: String, api_key: String, machine_name: String, opencode_db: Option<PathBuf>, claude_projects: Option<PathBuf>, codex_sessions: Option<PathBuf> }`.
  - `Config::load(path) -> Result<Option<Config>, FrameworkError>`. `Ok(None)` when the file is missing.
  - `Config::save(&self, path)` writes mode 0600 on unix.
  - `default_config_path()` is `$XDG_CONFIG_HOME/llm-hub/collector.toml`, else `~/.config/llm-hub/collector.toml`.
- `State` (JSON at `~/.local/share/llm-hub/collector-state.json`): `watermark(kind) -> i64` (0 when absent) and `set_watermark(kind, ms)`. Saved atomically (tmp + rename).
- Port `IngestPort: Send + Sync { fn send(&self, machine_name: &str, rows: &[CollectedRow]) -> Result<usize, ApplicationError>; }`.
  - Adapter `HttpIngestClient` (ureq): POST `{server_url}/v1/usage/ingest` with `Authorization: Bearer`.
  - 401/403 map to a clear `InvalidInput` message ("the key is invalid or lacks usage.ingest").
- `SyncUsage::run(&self, sources, &mut State, save: impl FnMut(&State)) -> Vec<SourceReport>`, per source:
  - `rows_since(watermark)` in batches of 500.
  - After each acknowledged batch: set the watermark to the batch's max `occurred_at_ms`, then call `save`.
  - On an error: stop that source and record the error. Other sources still run.
  - `SourceReport { kind, sent: usize, error: Option<String> }`.
- `main`: load the config. If it is missing and stdin is a terminal, prompt for server URL, key, and machine name (default from `hostname`), then save. If it is missing and not a terminal, print the path and an example, exit 1. Then build the sources, run the sync, print one line per source, and exit 1 if any source failed.

- [ ] Step 1: Tests with a fake `IngestPort` and an in-memory source:
  - `sends_rows_in_batches_and_advances_the_watermark`: 1200 rows give 3 batches, and the watermark ends at the max.
  - `a_failed_batch_does_not_advance_the_watermark`: the second batch fails, so the watermark is the first batch's max and `save` ran once.
  - `an_unchanged_source_sends_only_the_boundary`: rows at the watermark are resent; older ones are not.
  - `config_round_trips_and_is_private`: mode 0600.
  - `missing_config_is_none`
  - `state_survives_a_reload`
  
  Run `cargo test -p collector` and confirm it FAILS.
- [ ] Step 2: Implement. `cargo test -p collector` and clippy: PASS.
- [ ] Step 3: Manual: run the dev stack, create a dev key with `usage.ingest`, run `cargo run -p collector` against `http://127.0.0.1:8788`. Expect it to report rows sent. A second run sends only boundary rows.
- [ ] Step 4: Commit `feat(collector): push usage to the hub with a per-source watermark`.

### Task 5: Web "Local usage" view, docs and cleanup

**Files:**
- Create: `apps/web/src/routes/localUsage.tsx`, `apps/web/src/routes/localUsage.test.tsx`, `docs/collector.md`.
- Modify: `apps/web/src/router.tsx` and the sidebar (nav item "Local usage", needs `usage.read`), the key permission picker (offers `usage.ingest` if it doesn't already), `README.md`, `CLAUDE.md`, `.claude/rules/data-shape.md` (the collector no longer keeps `pricing.db`), and any mise task or doc that runs the collector TUI.

**Interfaces:**
- The page calls `GET /admin/collected-usage/summary` with a range picker (7/30/90 days, default 30). It shows:
  - totals: messages, tokens, cost
  - a daily table
  - a by-model table
  - a by-machine/source table
  - an empty state that points to `docs/collector.md`
- `docs/collector.md` covers:
  - creating a key with only `usage.ingest`
  - the config file fields
  - a first run
  - scheduling: a launchd plist every 15 min, and a systemd user service + timer
  - what is sent (no prompt text, only counts and ids)

- [ ] Step 1: vitest:
  - `renders totals and tables from the summary`
  - `shows the empty state`
  - `range picker refetches with from_ms`
  - the picker test offers `usage.ingest`
  
  Run `bun run test` and confirm it FAILS.
- [ ] Step 2: Implement. Then `bun run check:api && bun run typecheck && bun run lint && bun run test`: PASS.
- [ ] Step 3: Docs and cleanup. `mise run test` and `cargo test --workspace`: PASS.
- [ ] Step 4: Commit `feat(web): add the Local usage view` and `docs: document the collector`.
