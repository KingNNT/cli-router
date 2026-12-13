# LiteLLM-style gateway Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add model aliases, `/v1/models`, `/v1/responses`, retries/timeout and Prometheus metrics to the proxy, with correct per-request provider attribution.

**Architecture:** Aliases become a config section resolved inside `RoutingProvider` as pools with per-entry model overrides. `/v1/responses` translates to Chat Completions at the HTTP edge and reuses the OpenAI path. Retries/timeouts wrap routing; metrics decorate `RequestLogPort`.

**Tech Stack:** Rust 2024 (axum 0.7, tokio, rusqlite, serde_json, wiremock), React/TS web UI (bun, vitest, openapi-typescript).

**Spec:** `docs/superpowers/specs/2026-12-13-litellm-style-gateway-design.md`

## Global Constraints

- No new crates in any `Cargo.toml`; no new npm dependencies.
- Rings: `domain` ← `application` ← `adapters` ← `frameworks`; only `main.rs` wires concrete types.
- A config with no aliases and default router settings must behave exactly as before.
- Response headers: `x-cli-router-provider`, `x-cli-router-model`.
- Migrations: V15 `ALTER TABLE requests ADD COLUMN upstream_model TEXT;` V16 `model_aliases` table.
- Every admin DTO change: regenerate `apps/web/openapi.json` (`UPDATE_OPENAPI_SNAPSHOT=1 cargo test -p proxy --test openapi_snapshot`) and `bun run gen:api`.
- Gates per task: `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --check`; web tasks also `bun run typecheck && bun run lint && bun run test && bun run check:api` in `apps/web`.

## Review Focus

- Alias name that also matches a glob rule: alias must win (exact match first).
- Alias whose every target is monitor-parked or the provider gets disabled later: validation rejects disabled; parked → alias skipped, request falls through to glob rules.
- Streaming Responses request whose upstream errors (non-2xx): error body passes through untranslated, row logged as errored.
- Retry on a streaming 200 must never happen (body already flowing); retries only on buffered failures.
- `/metrics` must not grow unbounded when requests never finish (in-flight map pruned).

---

### Task 1: Per-request provider + upstream-model attribution

**Files:**
- Modify: `crates/proxy/src/adapters/providers/routing.rs`, `crates/proxy/src/adapters/storage/schema.rs`, `crates/proxy/src/adapters/storage/sqlite_request_log.rs`, `crates/proxy/src/domain/request_log.rs`, `crates/proxy/src/application/use_cases/handle_messages.rs`, `crates/proxy/src/application/use_cases/admin.rs`, `crates/proxy-admin-api/src/lib.rs`, `apps/web/src/routes/requests.tsx`, `apps/web/openapi.json`, `apps/web/src/api/schema.d.ts`

**Interfaces:**
- Produces: `pub const PROVIDER_HEADER: &str = "x-cli-router-provider"; pub const MODEL_HEADER: &str = "x-cli-router-model";` in `routing.rs` (re-exported from `adapters::providers`). `RequestUsage { provider: Option<String>, upstream_model: Option<String>, .. }`. `RequestRow.upstream_model: Option<String>`, `RecentRequestItem.upstream_model: Option<String>` (serde default).

- [ ] Step 1: Tests — routing: every `forward`/`forward_openai` result (glob, namespace) carries both headers with the leaf name and the model sent upstream (`namespace_route_sets_attribution_headers`, `glob_route_sets_attribution_headers`); storage: `complete_writes_provider_and_upstream_model` (provider overwritten only when `Some`); schema `v15_adds_upstream_model`; handle_messages: `completed_row_records_leaf_provider_and_upstream_model` and cost uses upstream model.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement: a `fn annotate(resp, provider, model) -> UpstreamResponse` applied at each return site in routing; `complete`/`fail` SQL `provider = COALESCE(?, provider), upstream_model = ?`; `HandleMessages` reads headers from the upstream response (strings), sets them on `RequestUsage`, and passes `upstream_model.unwrap_or(model)` to `compute_cost`.
- [ ] Step 4: Expose `upstream_model` in recent requests; web Requests table renders `model → upstream` when they differ. Regenerate snapshot + schema.
- [ ] Step 5: Gates pass; commit `feat(proxy): attribute requests to the leaf provider and upstream model`.

### Task 2: Model alias config, storage and admin API

**Files:**
- Modify: `crates/proxy/src/config.rs`, `crates/proxy/src/adapters/storage/schema.rs`, `crates/proxy/src/adapters/storage/db_config.rs`, `crates/proxy-admin-api/src/lib.rs`, `crates/proxy/src/application/use_cases/admin.rs`, `crates/proxy/src/frameworks/admin.rs`, `crates/proxy/src/frameworks/openapi.rs`, every `Config {` / `ConfigPayload {` literal (add `models: vec![]` / `Vec::new()`), `apps/web/openapi.json`, `apps/web/src/api/schema.d.ts`

**Interfaces:**
- Produces: `config::ModelAlias { name: String, strategy: RoutingStrategy, targets: Vec<ModelTarget> }`, `config::ModelTarget { provider: String, model: String }`, `Config.models: Vec<ModelAlias>` (serde default). DTOs `ModelAliasPayload { name, strategy: RoutingStrategyPayload, targets: Vec<ModelTargetPayload> }`, `ModelTargetPayload { provider, model }`, `ModelsSectionPayload { models: Vec<ModelAliasPayload> }`, `ConfigPayload.models` (serde default). `ConfigPatch::Models(ModelsSectionPayload)`. Route `PUT /admin/models` → `ConfigPayload`.

- [ ] Step 1: Tests — config validation: `alias_with_unknown_provider_rejected`, `alias_with_disabled_provider_rejected`, `duplicate_alias_rejected`, `alias_name_with_whitespace_rejected`, `alias_without_targets_rejected`, `models_only_config_is_valid` (empty routing + one alias). db_config: `model_aliases_round_trip`. schema: `v16_creates_model_aliases`. admin use case: `models_patch_replaces_models`, `delete_provider_referenced_by_alias_is_rejected`, payload round-trip. API test in `tests/config_sections_api.rs`: `put_models_updates_config`.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement per spec; `targets` stored as JSON text; strategy uses existing `strategy_to_str`/`parse_strategy`.
- [ ] Step 4: Regenerate snapshot + schema; gates pass; commit `feat(proxy): add model alias config section`.

### Task 3: Alias routing

**Files:**
- Modify: `crates/proxy/src/adapters/providers/routing.rs`, `crates/proxy/src/adapters/providers/builder.rs`
- Test: `crates/proxy/tests/model_aliases.rs` (new)

**Interfaces:**
- Consumes: Task 1 headers, Task 2 `Config.models`.
- Produces: `RoutingProviderBuilder::alias(self, name: &str, strategy: RoutingStrategy, targets: Vec<(Arc<dyn Provider>, String)>) -> Self`. `PoolEntry.model: Option<String>` (upstream override).

- [ ] Step 1: Integration tests with wiremock leaves: `alias_rewrites_model_for_target`, `alias_fails_over_to_second_target_on_5xx` (second target receives its own model), `alias_round_robin_cools_down_on_429`, `alias_beats_matching_glob_rule`, `parked_alias_falls_through_to_glob`, `alias_works_for_openai_client` (`/v1/chat/completions`), `alias_response_headers_name_target` (`x-cli-router-model` = target model).
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement: pool entries get `model: Option<String>`; before translation each attempt rewrites the body when `model` is set (reuse `rewrite_model_in_body`) and uses it for `supported_formats_for` and the attribution header; affinity id for alias entries is `provider/model`. Lookup order in `forward`/`forward_openai`: alias exact → namespace → glob. Builder: aliases added after rules, parked targets dropped with a warning, empty alias skipped.
- [ ] Step 4: Gates pass; commit `feat(proxy): route model aliases across provider targets`.

### Task 4: `GET /v1/models`

**Files:**
- Create: `crates/proxy/src/application/use_cases/list_models.rs`
- Modify: `crates/proxy/src/application/use_cases/mod.rs`, `crates/proxy/src/frameworks/server.rs`, `crates/proxy/src/frameworks/handler.rs`, `crates/proxy/src/frameworks/openapi.rs`, `crates/proxy/src/lib.rs`, `crates/proxy/src/main.rs`, test harnesses that call `build_router`/`serve`

**Interfaces:**
- Produces: `ListModels::new(config: Arc<RwLock<Config>>)`, `ListModels::execute(&self) -> Vec<ModelEntry>`, `ModelEntry { id: String, owned_by: String }`. `build_router(use_case, admin, data: DataState)` where `DataState { messages: Arc<HandleMessages>, list_models: Arc<ListModels> }`; `proxy::serve(addr, data, admin)`.

- [ ] Step 1: Tests — unit: aliases first then literal rule patterns, globs skipped, duplicates removed; HTTP (`tests/models_endpoint.rs`): OpenAI shape by default, Anthropic shape with `anthropic-version`, reachable with a non-loopback `Host`.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement; Anthropic `display_name` = id, `created_at` = `"1970-01-01T00:00:00Z"`.
- [ ] Step 4: Regenerate snapshot (route documented); gates pass; commit `feat(proxy): list models at /v1/models`.

### Task 5: Web Models screen

**Files:**
- Create: `apps/web/src/routes/models.tsx`, `apps/web/src/routes/modelsModel.ts`, `apps/web/src/routes/models.test.tsx`
- Modify: `apps/web/src/router.tsx`, `apps/web/src/components/Sidebar.tsx`, `apps/web/src/api/queries.ts`

**Interfaces:**
- Consumes: `PUT /admin/models` with `ModelsSectionPayload`.
- Produces: `useUpdateModels()` mutation; route `/models`, sidebar entry "Models" after "Routing".

- [ ] Step 1: Tests (pattern of `quota.test.tsx`): lists existing aliases; adding an alias with two targets PUTs the expected body; validation blocks empty name / name with spaces / duplicate names / alias without targets / target without model; server 400 shows "Not saved" banner.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement with `useSectionDraft`, `ProviderSelect`, strategy select (`STRATEGIES` from `routingModel.ts`), add/remove/reorder targets.
- [ ] Step 4: Web gates pass; commit `feat(web): manage model aliases`.

### Task 6: Responses ⇄ Chat translation (buffered)

**Files:**
- Create: `crates/proxy/src/adapters/translation/responses_to_chat.rs`
- Modify: `crates/proxy/src/adapters/translation/mod.rs`

**Interfaces:**
- Produces: `pub fn translate_request(body: &[u8]) -> Result<Vec<u8>, ProxyError>` (Responses → Chat), `pub fn translate_response(chat: &[u8], requested_model: &str) -> Result<Vec<u8>, ProxyError>` (Chat → Responses object).

- [ ] Step 1: Unit tests for every mapping listed in the spec's request and response bullets, plus rejections (`previous_response_id`, non-function tool, unknown item type) and `finish_reason: length` → `status: "incomplete"` with `incomplete_details.reason = "max_output_tokens"`.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement; consecutive `function_call` items fold into one assistant message with `tool_calls`; `function_call_output` → `tool` message.
- [ ] Step 4: Gates pass; commit `feat(proxy): translate responses api requests to chat completions`.

### Task 7: Responses streaming + `/v1/responses` endpoint

**Files:**
- Modify: `crates/proxy/src/adapters/translation/responses_to_chat.rs`, `crates/proxy/src/frameworks/handler.rs`, `crates/proxy/src/frameworks/server.rs`, `crates/proxy/src/frameworks/openapi.rs`
- Test: `crates/proxy/tests/responses_endpoint.rs` (new)

**Interfaces:**
- Consumes: Task 6; `HandleMessages::execute` with `ApiFormat::OpenAI`.
- Produces: `pub fn wrap_chat_stream_as_responses(stream: BoxedByteStream, requested_model: String) -> BoxedByteStream`; route `POST /v1/responses`.

- [ ] Step 1: Tests — unit: text stream emits the spec's event sequence with increasing `sequence_number` and final `response.completed` carrying usage; tool-call stream emits `function_call` item + argument deltas; length finish → `response.incomplete`. HTTP (wiremock OpenAI upstream and Anthropic upstream): buffered and streaming round trips, request row logged with tokens, upstream 4xx passes through.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement: the handler translates the body, calls `execute(OpenAI)`; for `Streaming` output it wraps the already-teed stream (usage parsed from chat SSE) and sets `content-type: text/event-stream`; for buffered 2xx it translates the body; non-2xx untouched.
- [ ] Step 4: Snapshot regen; gates pass; commit `feat(proxy): serve the openai responses api`.

### Task 8: Retries and request timeout

**Files:**
- Modify: `crates/proxy/src/config.rs`, `crates/proxy/src/adapters/storage/db_config.rs`, `crates/proxy/src/adapters/providers/routing.rs`, `crates/proxy/src/adapters/providers/builder.rs`, `crates/proxy/src/application/errors.rs`, `crates/proxy/src/frameworks/error.rs`, `crates/proxy-admin-api/src/lib.rs`, `crates/proxy/src/application/use_cases/admin.rs`, `apps/web/src/routes/settings.tsx` (+ test), snapshot + schema

**Interfaces:**
- Produces: `config::RouterSettings { num_retries: u32, request_timeout_secs: Option<u64> }`, `Config.router` (serde default). `RouterSettingsPayload { num_retries: u32, request_timeout_secs: Option<u64> }`, `ConfigPayload.router` (serde default), `SettingsPayload.router: Option<RouterSettingsPayload>`. `ProxyError::UpstreamTimeout { provider: String, secs: u64 }` → 504. `RoutingProviderBuilder::router(self, RouterSettings) -> Self`.

- [ ] Step 1: Tests — validation (`num_retries` ≤ 5, timeout 1..=3600); db round trip; routing with wiremock: `retries_buffered_503_then_succeeds`, `does_not_retry_400`, `retry_after_above_cap_is_returned`, `timeout_fails_over_to_next_target`, `timeout_on_last_target_is_504`, `no_retry_by_default`; settings patch keeps router when absent; web settings test saves both fields.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement per spec (`tokio::time::timeout` per leaf call; retry loop around the strategy dispatch in `forward`/`forward_openai`, buffered responses only).
- [ ] Step 4: Snapshot + schema regen; gates pass; commit `feat(proxy): retry transient upstream failures and enforce a request timeout`.

### Task 9: Prometheus metrics

**Files:**
- Create: `crates/proxy/src/adapters/metrics.rs`
- Modify: `crates/proxy/src/adapters/mod.rs`, `crates/proxy/src/frameworks/admin.rs` (route), `crates/proxy/src/frameworks/openapi.rs`, `crates/proxy/src/main.rs`, test harnesses building `AdminState`

**Interfaces:**
- Produces: `MetricsRequestLog::new(inner: Arc<dyn RequestLogPort>, registry: Arc<Metrics>)`, `Metrics::new()`, `Metrics::render(&self) -> String`; `AdminState.metrics: Arc<Metrics>`; route `GET /metrics` behind the host guard.

- [ ] Step 1: Tests — completed request increments requests/tokens/cost with upstream-model label; failed request counted with `status="errored"`; histogram buckets cumulative and `_count`/`_sum` correct; in-flight gauge goes up then down; `sweep_stale` prunes in-flight entries older than the cutoff; label values escaped; HTTP: `/metrics` 200 `text/plain; version=0.0.4`, 403 for non-loopback host.
- [ ] Step 2: Run, see failures.
- [ ] Step 3: Implement with `Mutex<BTreeMap>` counters (deterministic output order).
- [ ] Step 4: Gates pass; commit `feat(proxy): expose prometheus metrics`.

### Task 10: Docs

**Files:**
- Modify: `CLAUDE.md`, `docs/specs/provider-config.md`, `README.md` (if it lists endpoints)

- [ ] Step 1: Document aliases, `/v1/models`, `/v1/responses`, router settings, `/metrics`, attribution headers.
- [ ] Step 2: Commit `docs: document gateway features`.
