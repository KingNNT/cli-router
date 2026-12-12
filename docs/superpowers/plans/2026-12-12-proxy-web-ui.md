# Proxy Web UI Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A React web UI, embedded in and served by the `proxy` binary at `/ui`, with full parity to `proxy-tui` and safer section-scoped config writes.

**Architecture:** Rust side gains section-scoped admin write endpoints (server-side merge under the config write lock), a `GET /admin/provider-kinds` metadata endpoint, a loopback Host-header guard, and a `rust-embed`-backed `/ui` route. The SPA in `apps/web` talks only to the admin API, with TS types generated from a checked-in OpenAPI snapshot that a cargo test keeps in sync.

**Tech Stack:** Rust (axum 0.7, utoipa 5, rust-embed 8), Vite + React + TypeScript, bun, TanStack Query + TanStack Router, shadcn/ui + Tailwind, Recharts, zod, openapi-typescript + openapi-fetch, vitest + Testing Library, Biome.

**Spec:** `docs/superpowers/specs/2026-12-12-proxy-web-ui-design.md`

## Global Constraints

- UI served at `/ui` and `/ui/*` on the existing proxy listener; `GET /` unchanged.
- `proxy-tui` and `PUT /admin/config` behaviour unchanged; the web UI never calls `PUT /admin/config`.
- `cargo build` / `cargo test` must pass with no `apps/web/dist` and no bun installed.
- Every install path that builds the proxy binary runs `web:build` first and fails hard if it fails.
- Host guard allows hostnames `127.0.0.1`, `localhost`, `[::1]` with any port; everything else → 403. Hard-coded.
- New Rust DTOs live in `crates/proxy-admin-api` with `utoipa::ToSchema`; every new handler is registered in `frameworks/openapi.rs` `paths(...)`.
- Clean-architecture rings: merge logic in `application/use_cases/admin.rs`; serving, guard, handlers in `frameworks/`.
- No `anyhow`; errors go through `ProxyError`.
- Only new Rust dependency: `rust-embed` (add a row to `.claude/rules/rust-style.md` dependency table with its reason).
- JS: bun, Biome, vitest; app lives in `apps/web`; no root `package.json`.
- Secrets masked by default in the UI; a secret is only sent when the user typed a new one.
- Commits: Conventional Commits, no attribution lines. Pre-commit runs full `cargo test` (allow ~5 min).

## Review Focus

1. **Token refresh racing a web save** — a refresh landing between the browser's GET and its provider save must survive. Pinned by `update_provider_keeps_tokens_refreshed_after_client_read` (Task 1).
2. **Stale/forged Host values** — `127.0.0.1.evil.com`, `localhost.evil.com`, missing Host must be rejected; SSH-tunnel `localhost:9000` must pass. Pinned in Task 4.
3. **Deleting a provider still referenced by routing/quota** — must 400 with the validation message, config untouched. Pinned by `delete_referenced_provider_is_rejected` (Task 1).
4. **Deep link / refresh on `/ui/providers`** — must serve `index.html`, while a missing hashed asset (`/ui/assets/nope.js`) must 404, not return HTML. Pinned in Task 5.
5. **Server rejects a save** (invalid glob, bad thinking level) — form keeps the user's edits and shows the server message inline. Pinned in Task 8 and Task 10.

---

## File Structure

**Rust**
- Modify `crates/proxy-admin-api/src/lib.rs` — new DTOs: `ProviderUpdateRequest`, `RoutingSectionPayload`, `QuotaSectionPayload`, `SettingsPayload`, `ProviderKindInfo`, `ProviderKindsResponse`.
- Modify `crates/proxy/src/application/use_cases/admin.rs` — `PatchConfig` use case, `ConfigPatch` enum, shared locked-commit helper used by `UpdateConfig` too.
- Modify `crates/proxy/src/adapters/providers/token_refresh.rs` — save + reload while holding the config write lock.
- Create `crates/proxy/src/application/use_cases/provider_kinds.rs` (or a fn in `admin.rs` if that module is the norm) — `GetProviderKinds`.
- Modify `crates/proxy/src/frameworks/admin.rs` — new handlers + routes, `AdminState` fields.
- Create `crates/proxy/src/frameworks/host_guard.rs` — Host middleware.
- Create `crates/proxy/src/frameworks/web_ui.rs` — embedded asset serving.
- Modify `crates/proxy/src/frameworks/{mod.rs,server.rs,openapi.rs}`, `crates/proxy/src/main.rs` (wiring), `crates/proxy/Cargo.toml`, root `Cargo.toml`.
- Tests: `crates/proxy/tests/config_sections_api.rs`, `crates/proxy/tests/host_guard.rs`, `crates/proxy/tests/web_ui.rs`, `crates/proxy/tests/openapi_snapshot.rs`.

**Web** (`apps/web/`)
- `package.json`, `vite.config.ts`, `tsconfig*.json`, `biome.json`, `tailwind` config, `components.json` (shadcn), `index.html`, `openapi.json` (snapshot).
- `src/api/schema.d.ts` (generated), `src/api/client.ts`, `src/api/queries.ts`.
- `src/routes/` — `__root.tsx` (layout + sidebar), `status.tsx`, `providers/`, `routing.tsx`, `quota.tsx`, `settings.tsx`, `requests.tsx`, `usage.tsx`, `account.tsx`.
- `src/components/` — shared (`SecretField`, `ConfirmDialog`, `ErrorBanner`, `CopyButton`).
- `src/test/` — `fakeFetch.ts` helper.

**Tooling**
- `mise.toml` (`[tools] bun`), `.mise/tasks/web/build`, `.mise/tasks/dev/web`, install scripts, `.mise/tasks/tests/test_install_builds_web.sh`, `.gitignore`.

---

### Task 1: `PatchConfig` use case + locked commits

**Files:**
- Modify: `crates/proxy-admin-api/src/lib.rs`
- Modify: `crates/proxy/src/application/use_cases/admin.rs`
- Modify: `crates/proxy/src/adapters/providers/token_refresh.rs`
- Test: unit tests in `admin.rs` `mod tests`

**Interfaces:**
- Produces (DTOs, all `Serialize + Deserialize + ToSchema + Debug + Clone`):
  - `ProviderUpdateRequest { provider: ProviderPayload, #[serde(default)] keep_stored_auth: bool }`
  - `RoutingSectionPayload { routing: Vec<RoutingRulePayload>, #[serde(default)] affinity: AffinityPayload }`
  - `QuotaSectionPayload { quota: Vec<QuotaPayload> }`
  - `SettingsPayload { port: u16, #[serde(default)] proxy_db: Option<String>, #[serde(default)] pricing_db: Option<String> }`
- Produces (use case):
  - `pub enum ConfigPatch { CreateProvider(ProviderPayload), UpdateProvider { name: String, req: ProviderUpdateRequest }, DeleteProvider(String), Routing(RoutingSectionPayload), Quota(QuotaSectionPayload), Settings(SettingsPayload) }`
  - `pub struct PatchConfig` with `pub fn new(config: Arc<RwLock<Config>>, config_repo: Arc<dyn ConfigRepository>, live: Arc<LiveProvider>, http: reqwest::Client) -> Self` and `pub fn execute(&self, patch: ConfigPatch) -> Result<ConfigPayload, ProxyError>` (returns the config after the change).

- [ ] **Step 1: Write failing tests** (reuse the existing test fixtures in `admin.rs` for building a `Config`, fake `ConfigRepository`, `LiveProvider`):
  - `update_provider_keeps_tokens_refreshed_after_client_read`: config has provider `a` with `AnthropicOAuth{access_token:"A"}`; take `payload = config_to_payload(...)` (the stale client copy); write `access_token:"B"` into the shared `RwLock<Config>` (simulated refresh); `execute(UpdateProvider{name:"a", req:{provider: stale payload's `a` with thinking_level changed, keep_stored_auth:true}})` → stored auth access_token == `"B"`, thinking_level updated, repo saved once.
  - `update_provider_replaces_auth_when_not_keeping`: `keep_stored_auth:false`, body auth `ApiKey{value:"new"}` → stored auth is `ApiKey("new")`.
  - `create_provider_rejects_duplicate_name` → `ProxyError::BadRequest` containing `"already exists"`.
  - `update_provider_rejects_rename`: path `a`, body name `b` → BadRequest containing `"rename"`.
  - `update_unknown_provider_is_rejected` → BadRequest containing `"not found"`.
  - `delete_referenced_provider_is_rejected`: provider used by a routing rule → BadRequest, in-memory config and repo unchanged.
  - `routing_patch_leaves_providers_untouched`: after `Routing(...)`, providers (incl. auth) equal the pre-patch providers.
  - `settings_patch_updates_port_only`.
- [ ] **Step 2: Run** `cargo test -p proxy patch` → FAIL (types missing).
- [ ] **Step 3: Implement.** Extract a private helper `fn commit_locked(slot: &mut Config, payload: ConfigPayload, repo, live, http) -> Result<(), ProxyError>` from `UpdateConfig::execute` (payload_to_config → validate → save → reload → `*slot = new_cfg`). `PatchConfig::execute` takes `config.write()` once, builds `config_to_payload(&slot)`, applies the patch to that payload (for `keep_stored_auth`, keep the current payload's `auth`), then calls `commit_locked` while still holding the lock. Change `UpdateConfig::execute` to also run under the write lock via the same helper (behaviour otherwise unchanged).
- [ ] **Step 4: Move the save + reload in `token_refresh.rs` inside the write-lock scope** (currently the lock drops before `config_repo.save` / `live.reload`), so a refresh and a patch can't interleave.
- [ ] **Step 5: Run** `cargo test -p proxy` → PASS; `cargo clippy --workspace -- -D warnings` clean.
- [ ] **Step 6: Commit** `feat(proxy): add section-scoped config patch use case`

### Task 2: Section write endpoints

**Files:**
- Modify: `crates/proxy/src/frameworks/admin.rs`, `crates/proxy/src/frameworks/openapi.rs`, `crates/proxy/src/main.rs`
- Test: `crates/proxy/tests/config_sections_api.rs`

**Interfaces:**
- Consumes: `PatchConfig`, `ConfigPatch`, DTOs from Task 1.
- Produces routes (all respond `200 Json<ConfigPayload>`, `400 ApiError` on rejection, tag `Admin`):
  - `POST /admin/providers` body `ProviderPayload`
  - `PUT /admin/providers/:name` body `ProviderUpdateRequest`
  - `DELETE /admin/providers/:name`
  - `PUT /admin/routing` body `RoutingSectionPayload`
  - `PUT /admin/quota` body `QuotaSectionPayload`
  - `PUT /admin/settings` body `SettingsPayload`
- `AdminState` gains `pub patch_config: Arc<PatchConfig>`.

- [ ] **Step 1: Write failing integration tests** (follow the harness used by `tests/usage_summary_api.rs`: build router, bind `127.0.0.1:0`, reqwest):
  - `create_then_update_then_delete_provider` — each call returns 200 and the returned `ConfigPayload.providers` reflects the change.
  - `update_provider_with_keep_stored_auth_preserves_secret` — create with `ApiKey{value:"sk-1"}`, PUT with body auth `ApiKey{value:""}` + `keep_stored_auth:true` → GET `/admin/config` shows `"sk-1"`.
  - `invalid_routing_glob_returns_400_with_message` — body `ApiError` message non-empty; GET config unchanged.
  - `put_admin_config_still_works` — existing full PUT unaffected.
- [ ] **Step 2: Run** `cargo test -p proxy --test config_sections_api` → FAIL.
- [ ] **Step 3: Implement handlers + `#[utoipa::path]` annotations, register routes in `build_admin_router`, add paths and the four DTO schemas to `ApiDoc`, wire `PatchConfig` in `main.rs`.**
- [ ] **Step 4: Run** the test file → PASS; `cargo test -p proxy --test docs_server` still PASS.
- [ ] **Step 5: Commit** `feat(proxy): add section-scoped admin write endpoints`

### Task 3: `GET /admin/provider-kinds`

**Files:**
- Modify: `crates/proxy-admin-api/src/lib.rs`, `crates/proxy/src/application/use_cases/admin.rs` (or new `provider_kinds.rs`), `crates/proxy/src/frameworks/admin.rs`, `openapi.rs`
- Test: unit test next to the use case + one case in `tests/config_sections_api.rs`

**Interfaces:**
- Produces DTOs:
  - `ProviderKindInfo { kind: String, label: String, default_anthropic_base_url: Option<String>, default_openai_base_url: Option<String>, auth_types: Vec<String>, thinking_levels: Vec<String>, supports_thinking_mode: bool, supports_format_mode: bool, supports_sanitize_empty_tools: bool, preset_model_formats: Option<String>, suggested_test_model: Option<String> }`
  - `ProviderKindsResponse { kinds: Vec<ProviderKindInfo> }` — one entry per `ProviderKind` variant, in enum declaration order.
- Produces: `GetProviderKinds::execute(&self) -> ProviderKindsResponse`; route `GET /admin/provider-kinds`.

- [ ] **Step 1: Write failing tests:**
  - `provider_kinds_covers_every_kind` — 9 entries; `kind` strings equal `["anthropic","zai","deepseek","openai","codex","minimax","kimi","opencode_go","muse"]`.
  - `provider_kinds_sources_proxy_tables` — for each kind, URLs equal `upstream::default_urls(kind)`, `thinking_levels` equals `thinking::thinking_levels(kind)` mapped to their wire strings, `preset_model_formats` equals `upstream::preset_model_formats(kind)`.
  - `only_kimi_supports_sanitize_empty_tools`; `codex_auth_types_include_codex_auto`.
  - Integration: `GET /admin/provider-kinds` → 200, `kinds.len() == 9`.
- [ ] **Step 2: Run** → FAIL.
- [ ] **Step 3: Implement** by calling the existing proxy functions. Values that exist only in `proxy-tui` today move into the proxy as `ProviderKind` methods in `config.rs`: allowed auth types per kind (derive from what `payload_to_config`/`validate` accept), `supports_thinking_mode` (minimax), `supports_format_mode` (mirror the TUI's visibility rule in `proxy-tui/src/app.rs`), and `suggested_test_model` (copy the table at `proxy-tui/src/main.rs` `open_test_modal`: anthropic `claude-3-5-haiku-latest`, zai `glm-4.5-air`, deepseek `deepseek-chat`, openai `gpt-4o-mini`, kimi `kimi-k2-0711-preview`, others `None`). `proxy-tui` is not changed.
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(proxy): expose provider kind metadata endpoint`

### Task 4: Loopback Host guard

**Files:**
- Create: `crates/proxy/src/frameworks/host_guard.rs`
- Modify: `crates/proxy/src/frameworks/{mod.rs,admin.rs}` (apply to admin router), later `web_ui.rs` (Task 5)
- Test: unit tests in `host_guard.rs` + `crates/proxy/tests/host_guard.rs`

**Interfaces:**
- Produces: `pub fn is_loopback_host(host: &str) -> bool` and `pub async fn loopback_host_guard(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response` (403 plain-text `"forbidden host"` when rejected). Applied with `axum::middleware::from_fn` as a `layer` on the admin router and the web UI router only — not on `/v1/*` or docs.

- [ ] **Step 1: Write failing unit tests for `is_loopback_host`:** true for `127.0.0.1`, `127.0.0.1:8787`, `localhost`, `localhost:9000`, `[::1]`, `[::1]:8787`, `LOCALHOST:8787`; false for `127.0.0.1.evil.com`, `localhost.evil.com`, `evil.com`, `example.com:8787`, `""`, `[::2]:8787`.
- [ ] **Step 2: Write failing integration tests:** `admin_rejects_foreign_host` (reqwest with `Host: evil.com` header → 403), `admin_allows_tunnel_host` (`Host: localhost:9000` → 200 on `/admin/status`), `data_path_not_guarded` (`/v1/messages` with `Host: evil.com` is not 403).
- [ ] **Step 3: Run** → FAIL. **Step 4: Implement.** Missing Host header → 403. **Step 5: Run** → PASS, full `cargo test -p proxy` PASS (existing admin tests use `127.0.0.1`).
- [ ] **Step 6: Commit** `feat(proxy): reject non-loopback host on admin api`

### Task 5: Serve embedded UI at `/ui`

**Files:**
- Create: `crates/proxy/src/frameworks/web_ui.rs`
- Modify: root `Cargo.toml` (`rust-embed = { version = "8", features = ["mime-guess"] }` in `[workspace.dependencies]`), `crates/proxy/Cargo.toml`, `frameworks/{mod.rs,server.rs}`, `.claude/rules/rust-style.md` (dependency row), `.gitignore` (`apps/web/node_modules/`, `apps/web/dist/`)
- Test: unit tests in `web_ui.rs` + `crates/proxy/tests/web_ui.rs`

**Interfaces:**
- Produces: `pub fn build_web_ui_router() -> Router` (routes `/ui`, `/ui/`, `/ui/*path`, Host guard layered), merged in `build_router`.
- Internal testable core: `fn resolve(path: &str, lookup: impl Fn(&str) -> Option<Asset>) -> Response` where `struct Asset { bytes: Cow<'static, [u8]>, mime: String }`; the router passes a lookup backed by `#[derive(RustEmbed)] #[folder = "$CARGO_MANIFEST_DIR/../../apps/web/dist"] #[allow_missing = true] struct WebAssets;`.

- [ ] **Step 1: Write failing unit tests for `resolve` with a fake lookup:**
  - `serves_asset_with_mime_and_immutable_cache` — `assets/app-abc.js` → 200, `content-type: text/javascript`, `cache-control: public, max-age=31536000, immutable`.
  - `spa_route_falls_back_to_index` — `providers/edit` → index bytes, `text/html`, `cache-control: no-cache`.
  - `missing_asset_is_404` — `assets/nope.js` (path with a file extension) → 404, not HTML.
  - `placeholder_when_unbuilt` — lookup returns `None` for everything → 200 HTML containing `mise run web:build`.
- [ ] **Step 2: Integration test** `ui_route_responds_html` — `GET /ui` → 200, `text/html` (passes whether or not `dist` exists).
- [ ] **Step 3: Run** → FAIL. **Step 4: Implement.** **Step 5: Run** `cargo test --workspace` → PASS with no `apps/web/dist` present.
- [ ] **Step 6: Commit** `feat(proxy): serve embedded web ui at /ui`

### Task 6: OpenAPI snapshot + web scaffold + Status screen

**Files:**
- Create: `crates/proxy/tests/openapi_snapshot.rs`, `apps/web/**` (scaffold, layout, Status), `apps/web/openapi.json`
- Test: the snapshot test; `apps/web/src/routes/status.test.tsx`

**Interfaces:**
- Produces: `apps/web/src/api/client.ts` exporting `api` = `createClient<paths>({ baseUrl: "" })` (openapi-fetch); `src/api/queries.ts` exporting TanStack Query hooks named `use<Thing>` (`useStatus`, `useConfig`, `useProviderKinds`, ...) and mutation hooks that `invalidateQueries(["config"])` on success; `src/test/fakeFetch.ts` exporting `fakeFetch(routes: Record<string, (req: Request) => Response | Promise<Response>>)` keyed by `"METHOD /path"`.
- `package.json` scripts: `dev`, `build` (`tsc -b && vite build`), `typecheck`, `test` (`vitest run`), `lint` (`biome check .`), `gen:api` (`openapi-typescript openapi.json -o src/api/schema.d.ts`).
- Vite `base: "/ui/"`; dev proxy `/admin` and `/api-docs` → `process.env.PROXY_URL ?? "http://127.0.0.1:8787"`. Router `basepath: "/ui"`; `/ui` redirects to `/ui/status`.

- [ ] **Step 1: Write failing snapshot test** `openapi_snapshot_matches`: pretty-serialize `build_openapi_spec()` (trailing newline); if `UPDATE_OPENAPI_SNAPSHOT=1` write to `apps/web/openapi.json`, else assert equal with a failure message telling how to update. Run → FAIL (file missing); run with the env var → writes; run again → PASS.
- [ ] **Step 2: Scaffold `apps/web`** (bun create vite react-ts, Tailwind, shadcn init, TanStack Router/Query, openapi-fetch, openapi-typescript, zod, Recharts, Biome, vitest + @testing-library/react + jsdom). Run `bun run gen:api`. Root layout: sidebar with Status · Providers · Routing · Quota · Requests · Usage · Account · Settings; light/dark via `prefers-color-scheme`.
- [ ] **Step 3: Write failing test** `status.test.tsx`: fake `GET /admin/status` returning `{started_at_ms, uptime_seconds: 3725, total_requests: 42, ...}` → renders `1h 2m` and `42`; when the fake returns 500 → `ErrorBanner` visible.
- [ ] **Step 4: Implement Status route** (auto-refresh every 5 s). **Step 5: Run** `bun run typecheck && bun run lint && bun run test` → PASS.
- [ ] **Step 6: Commit** `feat(web): scaffold web ui with status screen`

### Task 7: Build & install wiring

**Files:**
- Modify: `mise.toml` (`[tools] bun = "1"`), every script under `.mise/tasks/prod/` that runs `cargo install ... --path crates/proxy`
- Create: `.mise/tasks/web/build`, `.mise/tasks/dev/web`, `.mise/tasks/tests/test_install_builds_web.sh`

**Interfaces:**
- `mise run web:build` — `cd apps/web && bun install --frozen-lockfile && bun run build`; non-zero exit on failure (`set -euo pipefail`).
- `mise run dev:web` — `PROXY_URL` from the dev port the `dev:paths` helper resolves, then `bun run dev`.

- [ ] **Step 1: Write failing shell test** `test_install_builds_web.sh`: for every file under `.mise/tasks/prod/` containing `--path crates/proxy` (exact proxy crate, not `proxy-tui`), assert a `mise run web:build` line appears before that line. Run `mise run test` → FAIL.
- [ ] **Step 2: Add the tasks and the `web:build` call** to each such script. **Step 3:** `mise run test` → PASS; `mise run web:build` produces `apps/web/dist/index.html`; `cargo run -p proxy` then `curl -s 127.0.0.1:8787/ui/status` returns the built `index.html`.
- [ ] **Step 4: Commit** `build: build web ui before installing the proxy`

### Task 8: Providers screen

**Files:**
- Create: `apps/web/src/routes/providers/{index.tsx,ProviderForm.tsx,TestProviderDialog.tsx}`, `apps/web/src/components/{SecretField,ConfirmDialog,ErrorBanner}.tsx`, tests alongside

**Interfaces:**
- Consumes: `useConfig`, `useProviderKinds`, mutations for `POST/PUT/DELETE /admin/providers`, `POST /admin/providers/{name}/test`.
- `ProviderForm` renders fields only from the selected kind's `ProviderKindInfo` (auth type options from `auth_types`, thinking level options from `thinking_levels`, `thinking_mode` only if `supports_thinking_mode`, `format_mode` only if `supports_format_mode`, `sanitize_empty_tools` only if `supports_sanitize_empty_tools`; URLs prefilled from defaults; `model_formats` prefilled from `preset_model_formats`). zod rules mirror `crates/proxy-tui/src/validate.rs`.

- [ ] **Step 1: Write failing tests:**
  - table lists providers with kind and mode; secret values never appear in the DOM until "reveal" is clicked.
  - `edit without touching secret sends keep_stored_auth true` — assert PUT body `keep_stored_auth === true`.
  - `typing a new secret sends keep_stored_auth false with the new value`.
  - switching kind to `codex` shows only auth types from that kind's `auth_types`.
  - `server 400 keeps edits and shows message` — fake PUT returns `{error:"bad glob"}` 400 → form still contains edited values, message visible.
  - delete requires confirm dialog; mode toggle (enabled/monitor/disabled) sends PUT with `mode`.
  - test dialog prefills `suggested_test_model`, shows latency / error body from `TestProviderResponse`.
- [ ] **Step 2: Run** `bun run test providers` → FAIL. **Step 3: Implement.** **Step 4: Run** typecheck/lint/test → PASS.
- [ ] **Step 5: Commit** `feat(web): add providers screen`

### Task 9: Auth flows

**Files:**
- Create: `apps/web/src/routes/providers/{OAuthDialog.tsx,MuseLoginDialog.tsx}`, `apps/web/src/components/CopyButton.tsx`, tests

**Interfaces:**
- Consumes: `POST /admin/oauth/{anthropic,openai,muse}/{start,complete}` (`StartOAuthRequest {provider_name}`, `StartOAuthResponse {authorization_url, state_id, user_code?}`, `CompleteOAuthRequest {state_id, code, provider_name}`). Muse completion semantics per `docs/superpowers/specs/2026-12-11-muse-provider-design.md`. Entry points: a "Sign in" row action shown for providers whose kind is anthropic / openai / muse.

- [ ] **Step 1: Write failing tests:**
  - Anthropic: click Sign in → start called with `provider_name` → `window.open(authorization_url, "_blank")` called → paste `code#state` → complete called with `code` = part before `#` → config query invalidated, dialog closes.
  - OpenAI: same shape against the openai endpoints.
  - Muse: shows `user_code` with a working copy button and the verification link; completes per the Muse spec; 502 from start shows the server message.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(web): add oauth and muse login flows`

### Task 10: Routing, Quota, Settings screens

**Files:**
- Create: `apps/web/src/routes/{routing,quota,settings}.tsx`, tests

**Interfaces:**
- Consumes: `PUT /admin/routing` (`RoutingSectionPayload`), `PUT /admin/quota` (`QuotaSectionPayload`), `PUT /admin/settings` (`SettingsPayload`). Each screen holds local unsaved state, shows an "unsaved changes" marker, and saves with one button.

- [ ] **Step 1: Write failing tests:**
  - routing: add / reorder / delete rule, provider + fallback selects list only existing providers, strategy select, affinity toggle + headers; Save sends the whole section; 400 keeps edits and shows message.
  - quota: add rule with provider/window/limits/warn_pct (default 80); Save sends section.
  - settings: changing port shows "restart required" notice after save.
  - navigating away with unsaved changes prompts confirmation.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement.** **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(web): add routing, quota and settings screens`

### Task 11: Requests, Usage, Account screens

**Files:**
- Create: `apps/web/src/routes/{requests,usage,account}.tsx`, tests

**Interfaces:**
- Consumes: `GET /admin/requests/recent?limit&offset`, `GET /admin/usage/summary`, `GET /admin/account/usage`, `GET /admin/quota/status`.

- [ ] **Step 1: Write failing tests:**
  - requests: paginates with limit/offset (page size 50) using `total_count`; client-side filter by provider/model/status on the loaded page.
  - usage: renders daily chart container and per-model table sortable by cost and tokens.
  - account: one card per provider with usage windows and per-model breakdown; provider in error state shows its message; quota status metrics show warn/exceeded states.
- [ ] **Step 2: Run** → FAIL. **Step 3: Implement** (account + quota auto-refresh 60 s). **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(web): add requests, usage and account screens`

### Task 12: Docs + end-to-end check

**Files:**
- Modify: `CLAUDE.md` (project overview: web UI at `/ui`, `apps/web`, new mise tasks, new admin endpoints in the proxy section, spec + plan links under "Design docs")

- [ ] **Step 1: Update `CLAUDE.md`.**
- [ ] **Step 2: Manual check:** `mise run dev:proxy` + `mise run dev:web` + `mise run dev:proxy-tui`; on each screen make a change in the web UI and confirm the TUI shows it (and vice versa for a provider edit). Sign in to one OAuth provider via the web UI.
- [ ] **Step 3: Gates:** `cargo fmt --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace`, `mise run test`, and in `apps/web`: `bun run typecheck && bun run lint && bun run test && bun run build` — all pass.
- [ ] **Step 4: Commit** `docs: document the proxy web ui`
