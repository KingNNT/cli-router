# Model-list split Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace `providers[]` + `routing[]` + `models[]` aliases with two lists, `credentials[]` and `models[]`, end to end (config, DB, router, admin API, TUI, web UI).

**Architecture:** New types and the router that resolves them are added first, beside the old ones (Tasks 1–2, workspace stays green). Task 3 swaps `Config` over in one atomic change and deletes the old types, `model_formats` and `/admin/providers*`. Tasks 4–5 do the web UI and docs.

**Tech Stack:** Rust (axum, rusqlite, serde, utoipa, wiremock), Ratatui, React 19 + shadcn + TanStack, bun, vitest.

**Spec:** `docs/superpowers/specs/2026-12-13-model-list-split-design.md`

## Global Constraints
- No back-compat: old `providers`/`routing` config, `/admin/providers*`, `/admin/routing`, `model_formats`, `provider_name` OAuth fields all go away.
- DB migration is one-way and keeps OAuth tokens and keys: a prod-shaped fixture DB must migrate with every `auth_*` value intact.
- `requests.provider` column and `provider` fields of usage/account/status DTOs keep their names (they hold the leaf credential name).
- Rust gates per task: `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`. Web gates (`apps/web`): `bun run typecheck && bun run lint && bun run test && bun run check:api && bun run build`.
- No new third-party crates. Ring rule: config types in `config.rs`, builder/router in `adapters/providers/`, use cases in `application/`.
- **Path naming:** the CC Safety Net hook blocks shell commands whose path contains the word "credentials". File and directory names in this work use `account`/`upstream` instead (e.g. `routes/accounts/`, `AccountsScreen`); the word still appears in types, JSON and UI labels. If a command is blocked, stop and report; do not work around it.

## Review Focus
- A prod-shaped DB (3 Anthropic OAuth providers in disabled/monitor, bearer providers, `opencode_go` with `model_formats`, one routing rule `deepseek`→`deepseek`) migrates, boots, and serves the same models as before. Test: `migration_keeps_prod_shaped_config` (Task 1).
- A wildcard model (`minimax-*`) with `model: "*"` sends the *client's* model name upstream, not `*`. Test in Task 2.
- A credential in `monitor` mode named in a model target is skipped; a model with no live target falls through to the next match instead of 500. Test in Task 2.
- Deleting a credential still named by a model target or quota rule is refused with the offenders listed. Test in Task 3.
- proxy-tui `put_config` round-trips `models` unchanged. Test in Task 3.

---

### Task 1: New config types, validation, storage and migration (additive)

**Files:**
- Modify: `crates/proxy/src/config.rs` (add types + `validate_model_list`), `crates/proxy/src/adapters/storage/schema.rs` (V17), `crates/proxy/src/adapters/storage/db_config.rs`
- Test: same files (`#[cfg(test)]`), `crates/proxy/tests/model_list_migration.rs`

**Interfaces:**
- Produces in `config.rs`:
  - `pub struct CredentialConfig { name: String, mode: ProviderMode, kind: ProviderKind, auth: AuthConfig, anthropic_base_url: Option<String>, openai_base_url: Option<String>, format_mode: FormatMode, thinking_mode: ThinkingMode, max_concurrent: Option<usize>, sanitize_empty_tools: bool }` (serde, defaults as `ProviderConfig` has today).
  - `pub struct ModelEntry { name: String, strategy: RoutingStrategy, targets: Vec<ModelTarget> }`
  - `pub struct ModelTarget { credential: String, model: String, thinking_level: ThinkingLevel, thinking_force: bool, format: Option<WireFormat> }` (`model` `"*"` = pass-through; `WireFormat` gains `Serialize/Deserialize` as `anthropic|openai|responses`).
  - `pub fn validate_model_list(credentials: &[CredentialConfig], models: &[ModelEntry]) -> Result<(), ConfigError>` implementing the spec's Validation section.
  - `pub fn migrate_legacy(providers: &[ProviderConfig], rules: &[RoutingRule], aliases: &[ModelAlias]) -> (Vec<CredentialConfig>, Vec<ModelEntry>)` — pure function used by the SQL migration and its tests.
- Produces in `db_config.rs`: `fn load_model_list(&Connection) -> Result<(Vec<CredentialConfig>, Vec<ModelEntry>), _>` and `fn save_model_list(&mut Connection, &[CredentialConfig], &[ModelEntry])` (not yet wired into `ConfigRepository`).

- [ ] **Step 1: Failing tests in `config.rs`** — `validate_model_list` rejects: empty/whitespace/duplicate model name; unknown credential; `disabled` credential target; `thinking_level` outside the kind's `thinking_levels`; invalid glob; zero credentials. Accepts a `monitor` target and wildcard name with `model: "*"`.
- [ ] **Step 2: Failing tests for `migrate_legacy`** — rule `deepseek`→`deepseek` becomes model `deepseek` with one target `{credential:"deepseek", model:"*"}`; rule with `fallback` keeps order; an alias keeps its targets; a provider's `thinking_level/force` land on every target generated for it; `model_formats = "minimax-*=anthropic,grok-4.5=responses"` on `opencode_go` yields models `minimax-*` and `grok-4.5` (targets `{opencode_go, "*", format}`) placed **before** that provider's plain rule; rule order follows `priority` then position.
- [ ] **Step 3: Implement types, `validate_model_list`, `migrate_legacy`** in `config.rs`. Run `cargo test -p proxy --lib config::` → pass.
- [ ] **Step 4: Failing test `migration_keeps_prod_shaped_config`** (`tests/model_list_migration.rs`): build a DB at user_version 16 with the prod-shaped rows (use `schema::ensure_current` on a copy trimmed to V16 via a test helper that stops at 16), run the V17 migration, assert: `credentials` has all 8 names with identical `auth_*` columns; `models` contains `deepseek` and the `opencode_go` format models; old tables are gone; `requests` row count unchanged.
- [ ] **Step 5: Implement V17** in `schema.rs`: create `credentials(position, name UNIQUE, kind, mode, base_url, openai_base_url, format_mode, thinking_mode, max_concurrent, sanitize_empty_tools, auth_type, auth_api_key, auth_bearer, auth_access_token, auth_refresh_token, auth_expires_at_ms)` and `models(position, name UNIQUE, strategy, targets TEXT /* JSON ModelTarget[] */)`. The SQL migration cannot call Rust, so V17 only creates the tables; `ensure_current` then runs `migrate_from_legacy(conn)` (Rust: read old tables via existing loaders, `migrate_legacy`, `save_model_list`, `DROP TABLE providers, routing_rules, model_aliases`) inside one transaction, guarded by "old tables exist". Make `ensure_current` order: SQL migrations, then the Rust step, then set `user_version` 17 after it succeeds.
- [ ] **Step 6: Gates** (`cargo fmt --check`, clippy, `cargo test --workspace`) → green. Commit `feat(proxy): add credential and model list types with legacy migration`.

### Task 2: Router and builder on the new types (additive)

**Files:**
- Modify: `crates/proxy/src/adapters/providers/routing.rs`, `builder.rs`, `upstream.rs`, `thinking.rs`
- Test: `crates/proxy/tests/model_list_routing.rs` (wiremock), unit tests in the same files

**Interfaces:**
- Consumes: Task 1 types.
- Produces:
  - `pub fn build_from_model_list(credentials: &[CredentialConfig], models: &[ModelEntry], affinity: &AffinityConfig, router: RouterSettings, http: reqwest::Client, quota: Arc<dyn QuotaPort>) -> Result<Arc<dyn Provider>, BuildError>`
  - `RoutingProvider` resolution: exact model name → `credential/model` namespace → wildcard names in list order (spec "Resolution order").
  - `PoolEntry` carries `{ upstream_model: Option<String>, thinking: Option<ThinkingPatch+force>, format: Option<WireFormat> }` per target; `"*"` target model means `upstream_model = None` (client name passes through).
  - Leaf per credential is built without thinking/format; the per-target thinking patch (`thinking_patch(kind, level)`) and format override are applied when the entry forwards.

- [ ] **Step 1: Failing wiremock tests** in `model_list_routing.rs`: (a) exact name beats a matching wildcard; (b) `acct/model` namespace works and does not resolve for a `monitor` credential; (c) wildcard `minimax-*` with `model:"*"` forwards the body's model unchanged; (d) target `thinking_level: High, thinking_force: true` on an `openai`-kind credential injects `reasoning_effort: "high"`, and a second model targeting the same credential with `Unset` does not; (e) target `format: Anthropic` on a credential with both URLs hits `/v1/messages`; (f) a model whose targets are all `monitor` falls through to the next wildcard; (g) two models sharing a credential share one semaphore (`max_concurrent: 1`).
- [ ] **Step 2: Run** `cargo test -p proxy --test model_list_routing` → fails to compile/fails.
- [ ] **Step 3: Implement** `build_from_model_list` and the `PoolEntry` per-target fields; reuse the existing failover/round-robin/cooldown/affinity/quota code paths untouched. Affinity id stays `"{credential}/{model}"` as today for targets with a model.
- [ ] **Step 4: Run** the new tests → pass; `cargo test --workspace` green (old builder still present). Commit `feat(proxy): route on credential/model lists with per-target thinking and format`.

### Task 3: Cut over (atomic): Config, DB, admin API, OAuth, TUI; delete the old model

**Files:**
- Modify: `crates/proxy/src/config.rs` (`Config { credentials, models, .. }`; delete `ProviderConfig`, `RoutingRule`, `MatchSpec`, `ModelAlias`, `parse_model_formats`), `adapters/storage/db_config.rs` (`ConfigRepository` loads/saves the new tables), `adapters/providers/{builder,model_formats,token_refresh,account_usage/*,upstream}.rs` (delete `model_formats.rs`; `build_from_config` calls `build_from_model_list`), `application/use_cases/{admin,provider_kinds,list_models}.rs`, `frameworks/{admin,server,openapi}.rs`, `main.rs`, `crates/proxy-admin-api/src/lib.rs`, `crates/proxy-tui/src/{client,app,ui,main}.rs`, `crates/proxy/tests/*.rs` fixtures.
- Delete: `crates/proxy/src/adapters/providers/model_formats.rs`.
- Test: updated existing tests plus the new ones below.

**Interfaces:**
- Produces (`proxy-admin-api`): `ConfigPayload { port, credentials: Vec<CredentialPayload>, models: Vec<ModelEntryPayload>, quota, affinity, router: RouterSettingsPayload, proxy_db, pricing_db }`; `CredentialPayload` (the old `ProviderPayload` minus `thinking_level/force/model_formats`); `ModelEntryPayload { name, strategy, targets: Vec<ModelTargetPayload> }`; `ModelTargetPayload { credential, model, thinking_level: Option<String>, thinking_force: bool, format: Option<String> }`; `CredentialUpdateRequest { credential, keep_stored_auth }`; `CredentialKindInfo` (was `ProviderKindInfo`) with `suggested_models: Vec<SuggestedModel { name, format }>` replacing the `model_formats` prefill.
- Routes: `POST /admin/credentials`, `PUT|DELETE /admin/credentials/{name}`, `POST /admin/credentials/{name}/test`, `GET /admin/credential-kinds`, `PUT /admin/models`, `PUT /admin/settings` (affinity + `router`). Removed: `/admin/providers*`, `/admin/provider-kinds`, `/admin/routing`.
- OAuth bodies: `provider_name` → `credential_name`.

- [ ] **Step 1: Failing tests first** (write against the new API in `crates/proxy/tests/`): `config_sections_api.rs` — `PUT /admin/models` round-trips; `PUT /admin/settings` updates affinity and router; `DELETE /admin/credentials/x` returns 409 listing a model target and a quota rule that name it; `POST /admin/credentials` with duplicate name 409; `GET /admin/credential-kinds` for `opencode_go` has `suggested_models` containing `minimax-*`→`anthropic` and `grok-4.5`→`responses`. `muse_login.rs` and OAuth tests use `credential_name`. `openapi_snapshot.rs` updated.
- [ ] **Step 2: Swap `Config` and repository**: `ConfigRepository` reads/writes `credentials` + `models`; `Config::validate` calls `validate_model_list`; `GetConfig`/`UpdateConfig`/`PatchConfig` and credential CRUD use cases operate on the new types; the delete-in-use check lives in the use case.
- [ ] **Step 3: Delete the old model**: remove `ProviderConfig`/`RoutingRule`/`ModelAlias`/`model_formats` code, the old builder functions, and the legacy loaders only if Task 1's migration no longer needs them — keep `migrate_legacy` input structs private to `schema.rs`/`migrate` (a small `LegacyProvider` row struct, not the public config types).
- [ ] **Step 4: Admin API + OpenAPI**: routes above; regenerate `apps/web/openapi.json` (`cargo test -p proxy --test openapi_snapshot` documents how to update) and `apps/web/src/api/schema.d.ts` (`bun run gen:api`).
- [ ] **Step 5: proxy-tui**: client/types follow the new payloads; providers list becomes **Credentials** (add/edit/delete/OAuth/test unchanged in behaviour); routing screen shows the models list read-only; `put_config` sends `models` back untouched. Failing-then-passing test: a client unit test that `get_config` → `put_config` preserves `models` and `router`.
- [ ] **Step 6: `/v1/models`** lists model entry names (exact and wildcard patterns); update `models_endpoint.rs` expectations.
- [ ] **Step 7: Gates** → `cargo fmt`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace` all green. Commit `feat(proxy)!: replace providers and routing with credentials and models`.

### Task 4: Web UI — Accounts (Credentials) and Models pages, Settings

**Files:**
- Create: `apps/web/src/routes/accounts/` (move from `routes/providers/`: `index.tsx`, `AccountForm.tsx`, `AuthSection.tsx`, `EndpointSection.tsx`, `SignInAction.tsx`, `OAuthDialog.tsx`, `MuseLoginDialog.tsx`, `TestAccountDialog.tsx`, `accountModel.ts`; delete `ThinkingSection.tsx`, `fixtures` updated).
- Modify: `routes/models.tsx` + `modelsModel.ts` (one list: name, strategy, targets with credential select, upstream model, thinking level, force, format; "Add from template" from `suggested_models`), `routes/settings.tsx` (Affinity + Retries/Timeout), `routes/quota.tsx` (credential names), `router.tsx` (`/credentials` route → `AccountsScreen`, remove `/routing`), `components/AppSidebar.tsx` (labels: Credentials, Models, Quota, Settings; drop Routing), `api/queries.ts`, all affected tests.
- Delete: `routes/routing.tsx`, `routingModel.ts`, `routing.test.tsx`.

**Interfaces:** Consumes the Task 3 `schema.d.ts`. `ThinkingLevel` options per target come from the selected credential's kind (`CredentialKindInfo.thinking_levels`).

- [ ] **Step 1: Failing tests**: Models — add model with two targets and save sends `PUT /admin/models` with thinking/format; choosing a credential of kind without thinking levels hides the thinking select; "Add from template" for an `opencode_go` credential inserts the `minimax-*` model with `format: anthropic`; wildcard name accepted; duplicate name blocked. Accounts — list/edit/delete show 409 message; sign-in flows keep working (`signIn.test.tsx` moved). Settings — saves affinity and router. Sidebar has no Routing link.
- [ ] **Step 2: Implement**; keep the sticky `SaveBar`, `UnsavedGuard` and card layout conventions from the shadcn polish work.
- [ ] **Step 3: Gates** (web) → green; visual check desktop + 700px. Commit `feat(web): credentials and models pages`.

### Task 5: Docs and real-DB verification

**Files:** Modify `docs/specs/provider-config.md`, `CLAUDE.md` (architecture + admin routes), `docs/superpowers/specs/2026-12-13-litellm-style-gateway-design.md` (note: superseded where it describes `models[]` aliases/`routing[]`).

- [ ] **Step 1: Update docs** to the new shape (examples for `credentials`, `models`, wildcard + `"*"`, per-target thinking/format, migration note, TUI read-only models).
- [ ] **Step 2: Verify on a copy of the dev DB** (never the live prod DB): stop nothing; use `docker compose -p cli-router-dev exec -T proxy sqlite3 <db> ".backup /tmp/pre.db"`, run the migration test binary against it, and confirm `GET /admin/config` on the dev stack shows the same 8 accounts, their `auth.type`, and the `deepseek` model. Record the result in the PR.
- [ ] **Step 3: Full gates** (Rust + web) → green. Commit `docs: describe credentials and models config`.
