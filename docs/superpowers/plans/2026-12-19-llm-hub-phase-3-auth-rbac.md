# llm-hub Phase 3 — Auth & RBAC Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every hub endpoint except `/healthz` requires a caller: a virtual API key on `/v1/*`, a login session on `/admin/*`; each is checked against spatie-style roles and permissions, and `llm.invoke:<glob>` limits which models a key may call.

**Architecture:** A new `Authenticator` port turns a raw key or session token into a `Principal` (user, optional key, effective `PermissionSet`). The real implementation, `AuthService`, sits in the application ring over two storage ports, `AuthRepository` (users, sessions, keys) and `RbacRepository` (roles, permissions, assignments), plus a `PasswordHasher`/`TokenService` crypto port. It has Postgres and in-memory adapters. Axum middleware authenticates, strips the caller's credential headers, and puts the `Principal` in request extensions. `HandleMessages` checks the model against `llm.invoke` before routing and logs `user_id`/`api_key_id`. Admin routes are grouped by required permission. Tests that are not about auth pass an allow-all `Authenticator` from `tests/common`, so the existing suite keeps its shape.

**Tech Stack:** Rust 2024, axum 0.7, sqlx 0.8 (Postgres), `argon2` 0.5 (new: password hashing), sha2, globset; React + TanStack + shadcn (web); ratatui + ureq (TUI).

**Spec:** `docs/superpowers/specs/2026-12-19-llm-hub-design.md` (section Auth and RBAC, Codex auto-auth, TUI, Web; phase 3 of Delivery phases).

## Global Constraints

- Tables exactly as the spec: `users (id, username unique, password_hash, is_active, created_at, last_login_at)`, `api_keys (id, user_id → users, name, prefix, key_hash unique, created_at, last_used_at, expires_at null, revoked_at null)`, `roles (id, name unique)`, `permissions (id, name unique)`, `role_has_permissions (role_id, permission_id)`, `model_has_roles (role_id, model_type, model_id)`, `model_has_permissions (permission_id, model_type, model_id)` with `model_type` `'user'` or `'api_key'`, `sessions (id, user_id, token_hash, created_at, expires_at, last_seen_at)`.
- Passwords: argon2id, crate defaults. Keys: `sk-hub-` + 32 random bytes base62; stored as SHA-256 hex; shown once; `prefix` = first 8 chars **after** `sk-hub-`. Sessions: 32 random bytes base62 token; cookie `llm_hub_session` with `HttpOnly; Secure; SameSite=Strict; Path=/`; same token accepted as `Authorization: Bearer`; stored hashed; 30-day sliding expiry.
- Permission catalogue (seeded): `llm.invoke:*`, `usage.ingest`, `usage.read`, `usage.read_all`, `credentials.read`, `credentials.write`, `models.read`, `models.write`, `settings.write`, `keys.manage`, `users.manage`. Role `admin` holds all of them. Concrete `llm.invoke:<glob>` rows are created on demand.
- Effective permissions = direct ∪ role permissions. `llm.invoke:<glob>` is matched with globset against the full requested model string; `llm.invoke:*` allows all. No match is **403 before routing**. `GET /v1/models` lists only invocable models.
- Key creation rule: every permission given to a key must be held by its owner. For an `llm.invoke` glob, the owner must hold `llm.invoke:*` or that exact glob. Roles given to a key are checked through their permissions.
- Routes: `/v1/*` takes a key (`x-api-key` or `Authorization: Bearer`). `/admin/*` and `/auth/me|logout` take a session (cookie or bearer). `/metrics` takes a session with `usage.read` (builder's call: session-protected). `/healthz` takes nothing. `host_guard` is removed. `POST /auth/login` is rate limited per IP and per username, in memory.
- The incoming `x-api-key` / `authorization` headers are never forwarded upstream. `AuthConfig::Passthrough` and `AuthConfig::CodexAuto` are removed (spec Codex auto-auth).
- `usage.read` scopes requests/usage to the caller's user; `usage.read_all` lifts it.
- First admin from `LLM_HUB_ADMIN_USERNAME` / `LLM_HUB_ADMIN_PASSWORD` when `users` is empty, given role `admin`. If `users` is empty and either is unset, the hub refuses to start. When users exist, the variables are ignored.
- `cargo test --workspace` stays DB-free (in-memory adapters). SQL is covered by `#[sqlx::test]` behind `pg-tests`. Refresh `.sqlx/` with `mise run db:prepare`.
- Ring rules, one error enum per ring, no `anyhow`. `globset` is allowed in `application` (as in `config.rs`). The only new dependency is `argon2` (its `password_hash::rand_core::OsRng` also serves token randomness; base62 is hand-rolled).
- Wire contract of `/v1/*` for clients is unchanged apart from needing a key. The running cli-router prod stack stays untouched.

## Review Focus

1. **A revoked key, or a key of a deactivated user, inside the auth cache window.** Expected: rejected on the very next request. Revocation and deactivation clear the cache. Pinned in Task 3 (`revoked_key_is_rejected_immediately`, `deactivated_owner_rejects_key`).
2. **The virtual key reaching the upstream provider.** Expected: the upstream sees only the credential's own auth, never `sk-hub-…`. Pinned in Task 4 (`virtual_key_is_not_forwarded_upstream`).
3. **Namespaced and side-door model names.** Expected: `glm-*` does not allow `zai/glm-4.7`; `/v1/messages/count_tokens` and `/v1/responses` are checked like `/v1/messages`. Pinned in Task 4 (`namespaced_model_needs_its_own_glob`, `count_tokens_and_responses_check_the_model`).
4. **Login guessing.** Expected: 429 after 5 failures in 15 minutes per username and per IP, unknown usernames included. An unknown user and a wrong password give the same 401 body. Pinned in Task 6.
5. **Startup with an empty `users` table.** Expected: refuses without the two admin variables. With users present, a changed `LLM_HUB_ADMIN_PASSWORD` does not reset anything. Pinned in Task 8.

---

## File structure

| path | responsibility |
|---|---|
| `crates/hub/migrations/0002_auth.sql` | auth tables, seed catalogue + `admin` role, `requests` FKs + indexes |
| `crates/hub/src/domain/auth.rs` | plain records: `UserRecord`, `ApiKeyRecord`, `SessionRecord`, `Role`, `SubjectRef` |
| `crates/hub/src/application/auth/permissions.rs` | `PermissionSet`, catalogue constants, `covers` rule |
| `crates/hub/src/application/auth/ports.rs` | `AuthRepository`, `RbacRepository`, `PasswordHasher`, `TokenService`, `Authenticator` |
| `crates/hub/src/application/auth/service.rs` | `AuthService` (implements `Authenticator`, cache) |
| `crates/hub/src/application/auth/use_cases.rs` | login/logout/me, keys, users, roles, bootstrap admin |
| `crates/hub/src/adapters/auth/crypto.rs` | `Argon2Hasher`, `RandomTokens` (base62, sha256) |
| `crates/hub/src/adapters/storage/pg/auth.rs` | `PgAuthRepository` (both repository ports) |
| `crates/hub/src/adapters/storage/memory_auth.rs` | `InMemoryAuthRepository` (both repository ports) |
| `crates/hub/src/frameworks/auth.rs` | middlewares, `/auth/*` handlers, login rate limiter, cookie helpers |
| `crates/hub/src/frameworks/access.rs` | `/admin/keys`, `/admin/users`, `/admin/roles`, `/admin/permissions` handlers |
| `crates/hub-api/src/lib.rs` | auth/keys/users/roles DTOs |
| `apps/web/src/routes/{login,keys,users}.tsx` | new pages |
| `crates/hub-tui/src/{session.rs,client.rs,app.rs,ui.rs,main.rs}` | login screen, token file, bearer |

---

### Task 1: Schema and permission model

**Files:** Create `crates/hub/migrations/0002_auth.sql`, `crates/hub/src/domain/auth.rs`, `crates/hub/src/application/auth/{mod.rs,permissions.rs}`. Modify `crates/hub/tests/pg_migrations.rs`.

**Interfaces:**
- Produces (domain):
  - `pub enum SubjectKind { User, ApiKey }` with `as_str() -> &'static str` (`"user"` / `"api_key"`).
  - `pub struct SubjectRef { pub kind: SubjectKind, pub id: i64 }`
  - `pub struct UserRecord { id: i64, username: String, password_hash: String, is_active: bool, created_at_ms: i64, last_login_at_ms: Option<i64> }`
  - `pub struct ApiKeyRecord { id: i64, user_id: i64, name: String, prefix: String, created_at_ms: i64, last_used_at_ms: Option<i64>, expires_at_ms: Option<i64>, revoked_at_ms: Option<i64> }`
  - `pub struct SessionRecord { id: i64, user_id: i64, expires_at_ms: i64 }`
  - `pub struct Role { id: i64, name: String, permissions: Vec<String> }`
  - All fields are `pub`. These are derive Debug/Clone/PartialEq.
- Produces (application):
  - `pub const CATALOGUE: &[&str]` (the 11 seeded names, in Global Constraints order).
  - `pub const INVOKE_PREFIX: &str = "llm.invoke:"`.
  - `pub struct PermissionSet` with:
    - `from_names(impl IntoIterator<Item = String>) -> Self`
    - `has(&self, name: &str) -> bool`
    - `may_invoke(&self, model: &str) -> bool`
    - `covers(&self, requested: &str) -> bool`
    - `names(&self) -> Vec<String>` (sorted)
  - `pub fn is_valid_permission(name: &str) -> bool`: catalogue member, or `llm.invoke:` + a non-empty valid glob.

- [ ] **Step 1: Failing tests.**
  - Unit tests in `permissions.rs`:
    - `invoke_star_allows_everything`
    - `glob_matches_full_model_string`: `llm.invoke:glm-*` allows `glm-4.7` and refuses `zai/glm-4.7`; `llm.invoke:zai/*` allows `zai/glm-4.7`.
    - `covers_requires_exact_glob_or_star`: an owner with `llm.invoke:glm-*` covers `llm.invoke:glm-*` but not `llm.invoke:glm-4*`; an owner with `llm.invoke:*` covers both; `usage.read` is covered only when held.
    - `invalid_permission_names_are_rejected`: `llm.invoke:`, `llm.invoke:[`, and `foo` are invalid.
  - pg test `auth_seed_has_catalogue_and_admin_role`: `SELECT count(*) FROM permissions` = 11, and role `admin` has 11 permissions.
- [ ] **Step 2:** Run `cargo test -p hub --lib permissions` and `mise run test:pg -- --test pg_migrations`. Both FAIL.
- [ ] **Step 3: Implement.**
  - Migration 0002 creates the tables of Global Constraints:
    - `bigserial` ids and `timestamptz` times.
    - `api_keys.user_id` and `sessions.user_id` use `ON DELETE CASCADE`.
    - `model_has_*` get a composite PK and a `CHECK (model_type IN ('user','api_key'))`.
    - `sessions.token_hash` is unique.
    - It inserts the catalogue and the `admin` role with all of it.
    - It adds `requests.user_id → users ON DELETE SET NULL` and `requests.api_key_id → api_keys ON DELETE SET NULL`, plus indexes `(user_id, started_at)` and `(api_key_id, started_at)`.
  - `PermissionSet` compiles each `llm.invoke:` glob once with `globset::Glob::new(..).compile_matcher()`.
- [ ] **Step 4:** Both commands PASS. Run `cargo test --workspace` and expect it green.
- [ ] **Step 5: Commit.** `feat(hub): add auth schema and permission model`

### Task 2: Storage and crypto adapters

**Files:**
- Create `application/auth/ports.rs`, `adapters/auth/{mod.rs,crypto.rs}`, `adapters/storage/pg/auth.rs`, `adapters/storage/memory_auth.rs`, `crates/hub/tests/pg_auth.rs`.
- Modify `crates/hub/Cargo.toml` (`argon2 = "0.5"`).

**Interfaces:**
- Produces (ports; all `#[async_trait]`, `Send + Sync`, errors `ProxyError`):
  - `AuthRepository`:
    - `count_users() -> u64`
    - `create_user(username, password_hash) -> i64` (duplicate username → `ProxyError::Conflict`)
    - `user_by_username(&str) -> Option<UserRecord>`
    - `user_by_id(i64) -> Option<UserRecord>`
    - `list_users() -> Vec<UserRecord>`
    - `update_user(id, is_active: Option<bool>, password_hash: Option<String>)`
    - `touch_login(id, now_ms)`
    - `create_session(user_id, token_hash, now_ms, expires_at_ms) -> i64`
    - `session_by_hash(&str) -> Option<SessionRecord>`
    - `extend_session(id, now_ms, expires_at_ms)`
    - `delete_session(token_hash)`
    - `delete_user_sessions(user_id)`
    - `create_api_key(user_id, name, prefix, key_hash, now_ms, expires_at_ms: Option<i64>) -> i64`
    - `api_key_by_hash(&str) -> Option<ApiKeyRecord>`
    - `list_api_keys(user_id: Option<i64>) -> Vec<ApiKeyRecord>`
    - `revoke_api_key(id, user_id: Option<i64>, now_ms) -> bool` (`Some(uid)` scopes to that owner)
    - `touch_api_key(id, now_ms)`
  - `RbacRepository`:
    - `permissions_of(SubjectRef) -> Vec<String>` (direct ∪ roles)
    - `direct_of(SubjectRef) -> (Vec<String> /*roles*/, Vec<String> /*permissions*/)`
    - `list_roles() -> Vec<Role>`
    - `create_role(name, permissions: &[String]) -> i64`
    - `set_role_permissions(role_id, &[String])`
    - `delete_role(role_id)` (refuses `admin` → `Conflict`)
    - `assign(SubjectRef, roles: &[String], permissions: &[String])`: replaces the subject's direct roles and permissions; unknown role → `BadRequest`; permission rows are created on demand.
  - `PasswordHasher`:
    - `hash(&self, password: &str) -> Result<String, ProxyError>`
    - `verify(&self, password: &str, hash: &str) -> bool`
  - `TokenService`:
    - `new_api_key(&self) -> String` (`sk-hub-…`)
    - `new_session_token(&self) -> String`
    - `digest(&self, token: &str) -> String` (sha256 hex)
  - Adapters: `Argon2Hasher`, `RandomTokens`, `PgAuthRepository::new(PgPool)`, `InMemoryAuthRepository::new()`. Each repository struct implements both repository ports.

- [ ] **Step 1: Failing tests.**
  - crypto:
    - `api_key_has_prefix_and_43_base62_chars`
    - `hash_verify_round_trip_and_wrong_password_fails`
    - `digest_is_stable_sha256_hex`
  - A shared behaviour suite, `async fn repo_contract(a: &dyn AuthRepository, r: &dyn RbacRepository)` in `memory_auth.rs`, run once by a unit test for the in-memory adapter and once by `pg_auth.rs::pg_repository_meets_the_contract`. It covers:
    - duplicate username → Conflict
    - session round trip and delete
    - revoke scoped to owner (another user's id → `false`)
    - `permissions_of` = direct ∪ role
    - `assign` replaces
    - `delete_role("admin")` → Conflict
    - an unknown role → BadRequest
- [ ] **Step 2:** Run `cargo test -p hub --lib auth` and `mise run test:pg -- --test pg_auth`. Both FAIL.
- [ ] **Step 3: Implement.** Pg uses `query!` macros; run `mise run db:prepare`. In-memory uses `parking_lot::Mutex` over plain vecs/maps.
- [ ] **Step 4:** Both PASS. `cargo test --workspace` is green.
- [ ] **Step 5: Commit.** `feat(hub): add auth storage and crypto adapters`

### Task 3: AuthService and auth use cases

**Files:** Create `application/auth/{service.rs,use_cases.rs}`. Modify `application/errors.rs`.

**Interfaces:**
- Produces:
  - `ProxyError::Unauthorized(String)`, `ProxyError::Forbidden(String)`, `ProxyError::TooManyRequests { retry_after_secs: u64 }`.
  - `pub struct Principal { pub user_id: i64, pub username: String, pub api_key_id: Option<i64>, pub permissions: PermissionSet }`
  - `#[async_trait] pub trait Authenticator: Send + Sync` with:
    - `async fn by_api_key(&self, raw: Option<&str>) -> Result<Principal, ProxyError>`
    - `async fn by_session(&self, token: Option<&str>) -> Result<Principal, ProxyError>`
    - Both fail with `Unauthorized` on a missing or bad credential.
    - It lives in `ports.rs`.
  - `AuthService::new(auth: Arc<dyn AuthRepository>, rbac: Arc<dyn RbacRepository>, hasher: Arc<dyn PasswordHasher>, tokens: Arc<dyn TokenService>, clock: Arc<dyn Clock>)`. It implements `Authenticator` and also provides:
    - `login(username, password) -> Result<(String /*token*/, Principal), ProxyError>`
    - `logout(token)`
    - `invalidate()` (clears caches; called by every RBAC/user/key write use case)
  - Caching:
    - Principals are cached by token digest for 30 s.
    - A key's `last_used_at` is touched at most once per 60 s.
    - Each session request extends `expires_at` to now + 30 days, at most once per hour.
  - Use cases in `use_cases.rs`, each holding `Arc<AuthService>`, the repos and the hasher/tokens as needed:
    - `BootstrapAdmin::run(username: Option<&str>, password: Option<&str>) -> Result<bool /*created*/, ProxyError>`
    - `CreateApiKey::execute(owner: &Principal, NewKey { name, expires_at_ms, roles, permissions }) -> (String /*secret*/, ApiKeyRecord)`
    - `RevokeApiKey::execute(caller: &Principal, id)`
    - `ListApiKeys::execute(caller) -> Vec<ApiKeyView>`
    - `ManageUsers`: `list`, `create(username, password, roles, permissions)`, `update(id, is_active, password, roles, permissions)`
    - `ManageRoles`: `list`, `create`, `set_permissions`, `delete`
  - Rules:
    - `CreateApiKey` enforces the key creation rule with `owner.permissions.covers`; otherwise `Forbidden("permission '<p>' is not held by the key owner")`.
    - A key without any permission or role is `BadRequest`.
    - Deactivating a user deletes their sessions.
    - Every write calls `invalidate()`.

- [ ] **Step 1: Failing tests** (in-memory adapters, a fixed clock):
  - `login_then_session_authenticates`
  - `wrong_password_and_unknown_user_give_same_error`
  - `expired_session_is_rejected`
  - `session_expiry_slides`
  - `revoked_key_is_rejected_immediately` (authenticate once to warm the cache, revoke, authenticate again → Unauthorized)
  - `deactivated_owner_rejects_key`
  - `expired_key_is_rejected`
  - `key_permissions_are_its_own_not_the_owners` (the owner holds `llm.invoke:*`; the key has `llm.invoke:glm-*` → `may_invoke("claude-x")` is false)
  - `key_cannot_exceed_owner` (an owner with `llm.invoke:glm-*` asking for `llm.invoke:*` → Forbidden; asking for role `admin` without holding all its permissions → Forbidden)
  - `bootstrap_creates_admin_once`: an empty store plus both names → `true` and the user holds `users.manage`; a second run with a different password → `false` and the old password still logs in; an empty store with a missing name → `BadRequest("no users: set LLM_HUB_ADMIN_USERNAME and LLM_HUB_ADMIN_PASSWORD")`
- [ ] **Step 2:** Run `cargo test -p hub --lib auth::`. FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** PASS. `cargo test --workspace` is green.
- [ ] **Step 5: Commit.** `feat(hub): authenticate keys and sessions with cached permissions`

### Task 4: Data path — key auth on `/v1/*`

**Files:**
- Create `frameworks/auth.rs` (key middleware part).
- Modify:
  - `frameworks/{server.rs,handler.rs,error.rs,mod.rs}`
  - `application/use_cases/{handle_messages.rs,list_models.rs}`
  - `domain/request_log.rs`
  - `adapters/storage/pg/request_log.rs`, `adapters/storage/memory.rs`
  - `crates/hub/tests/common/mod.rs` and every test that builds `AdminState` or calls `HandleMessages::new`.

**Interfaces:**
- Consumes: `Authenticator`, `Principal` (Task 3).
- Produces:
  - `AdminState` gains `authenticator: Arc<dyn Authenticator>`; `build_router` keeps its signature.
  - `pub async fn require_api_key(State(auth): State<Arc<dyn Authenticator>>, mut req: Request, next: Next) -> Result<Response, ProxyError>`:
    - reads `x-api-key`, else `Authorization: Bearer`
    - removes both headers
    - inserts the `Principal` into extensions
  - `HandleMessagesInput` and `CountTokensInput` gain `caller: Principal`. `HandleMessages::new` drops its `user_id` parameter.
  - `RequestStart` gains `api_key_id: Option<i64>`. `RequestRow` gains `user_id: Option<i64>, api_key_id: Option<i64>`.
  - `ListModels::execute(&self, caller: &Principal)` returns only the models with `caller.permissions.may_invoke(&id)`.
  - Error mapping:
    - `Unauthorized` → 401, type `authentication_error`
    - `Forbidden` → 403, type `permission_error`
    - `TooManyRequests` → 429 with `retry-after`
  - Test helper `tests/common/mod.rs::allow_all() -> Arc<dyn Authenticator>`: any or no key gives user 1 with `llm.invoke:*` and all catalogue permissions.

- [ ] **Step 1: Failing tests** (new `crates/hub/tests/auth_data_path.rs`, real `AuthService` over the in-memory repo, wiremock upstream):
  - `missing_key_is_401`
  - `unknown_key_is_401`
  - `key_without_model_permission_is_403_and_not_routed` (wiremock expects 0 calls)
  - `namespaced_model_needs_its_own_glob` (`glm-*` key → `zai/glm-4.7` is 403)
  - `count_tokens_and_responses_check_the_model`
  - `virtual_key_is_not_forwarded_upstream`: the upstream request has no `sk-hub-` in any header; the credential is `api_key` `secret`, so `x-api-key: secret` arrives.
  - `models_list_is_filtered`
  - `request_log_records_user_and_key` (`recent` row has `user_id` and `api_key_id`)
- [ ] **Step 2:** Run `cargo test -p hub --test auth_data_path`. FAIL.
- [ ] **Step 3: Implement.**
  - The model check sits in `HandleMessages::execute` right after `parse_model_and_stream`, before quota and log; `count_tokens` reads `model` from the JSON body.
  - Update every `AdminState` literal and `HandleMessages::new` call (Interfaces list) to pass `common::allow_all()` and drop the `user_id` argument.
  - `main.rs` builds the real `AuthService` over `PgAuthRepository` now; the admin bootstrap comes in Task 8 (until then nobody can log in, which is acceptable mid-branch).
- [ ] **Step 4:** PASS. `cargo test --workspace` is green; `mise run test:pg` is green.
- [ ] **Step 5: Commit.** `feat(hub)!: require a virtual key on /v1 and check model permissions`

### Task 5: Remove `Passthrough` and `CodexAuto`

**Files:** Every use site listed by `rg -n "Passthrough|CodexAuto|codex_auto|passthrough" crates apps/web/src`, except `Direction::Passthrough` (translation, unrelated). This includes:
- `adapters/providers/{codex_auto.rs (delete),builder.rs,messages_protocol.rs,codex.rs,token_refresh.rs,account_usage/codex.rs}`
- `config.rs`, `config_columns.rs`, `use_cases/{admin.rs,credential_kinds.rs}`
- `hub-api`, hub-tui `{app.rs,ui.rs,main.rs,validate.rs}`
- web `routes/accounts/*`, `routes/models.test.tsx`
- `docker-compose.yml` (drop the `~/.codex` mount)

**Interfaces:**
- `AuthConfig` keeps `ApiKey`, `Bearer`, `AnthropicOAuth`, `OpenAiOAuth`. It has no `Default`. An unknown stored `auth_type` is a load error: `ConfigError::Validation("credential '<name>': unknown auth type '<t>'")`.
- `AuthHeader` loses `Passthrough`: every provider always strips incoming `x-api-key`/`authorization`.
- `import_sqlite` maps both `passthrough` and `codex_auto` to `openai_oauth` without tokens (warning names them). Rationale: they have no usable secret on the server.

- [ ] **Step 1: Failing tests.**
  - `config_columns::unknown_auth_type_is_an_error`
  - pg_import `passthrough_becomes_openai_oauth`
  - hub-api `auth_payload_rejects_passthrough` (deserialising `{"type":"passthrough"}` fails)
  - Tests that asserted passthrough behaviour (`common::passthrough` helper, `integration.rs` `UpstreamProvider` with `AuthHeader::Passthrough`, TUI/web tests) are rewritten to use `api_key`. Delete only tests whose whole subject is passthrough or codex_auto.
- [ ] **Step 2:** Run the three new tests. FAIL.
- [ ] **Step 3: Implement.** Regenerate the OpenAPI snapshot (`UPDATE_OPENAPI_SNAPSHOT=1 cargo test -p hub --test openapi_snapshot`) and run `bun run gen:api`.
- [ ] **Step 4:** Green:
  - `cargo test --workspace`
  - `mise run test:pg`
  - in `apps/web`: `bun run check:api && bun run typecheck && bun run lint && bun run test`
  - `mise run test`
- [ ] **Step 5: Commit.** `feat!: remove passthrough and codex_auto credential auth`

### Task 6: Sessions, `/auth/*`, admin permissions, access API

**Files:**
- Modify `frameworks/{auth.rs,admin.rs,server.rs,openapi.rs}`, `crates/hub-api/src/lib.rs`.
- Create `frameworks/access.rs`, `crates/hub/tests/auth_admin.rs`.
- Delete `frameworks/host_guard.rs`, `crates/hub/tests/host_guard.rs`, and the host tests in `metrics_endpoint.rs`/`models_endpoint.rs`.

**Interfaces:**
- Consumes: Task 3 use cases.
- Produces:
  - `pub async fn require_session(State(auth), req, next)`:
    - Reads the cookie `llm_hub_session`, else bearer.
    - Inserts the `Principal`.
  - `fn require(permission: &'static str)` route layer: 403 unless `principal.permissions.has(permission)`.
  - `/healthz`: GET, 200 `ok`, no auth. The compose healthchecks switch to it.
  - `POST /auth/login {username, password}`:
    - 200 `{ token, user: MeResponse }` and a `Set-Cookie`.
    - Rate limiter `LoginLimiter` (in memory): 5 failures per 15 min, keyed by username and by client IP. The IP is the rightmost `X-Forwarded-For` entry, else the peer address via `ConnectInfo`.
    - Over the limit: 429 even with a right password.
  - `POST /auth/logout`: clears the cookie (`Max-Age=0`), deletes the session.
  - `GET /auth/me`: `MeResponse { id, username, permissions: Vec<String> }`.
  - Admin permission map:

    | permission | routes |
    |---|---|
    | `usage.read` | `/admin/status`, `/metrics`, `/admin/requests/recent`, `/admin/usage/summary` |
    | `usage.read_all` | `/admin/account/usage`, `/admin/quota/status` |
    | `credentials.read` | `GET /admin/config`, `/admin/credential-kinds` |
    | `credentials.write` | credential CRUD/test, `/admin/oauth/*` |
    | `models.write` | `PUT /admin/models` |
    | `settings.write` | `PUT /admin/settings`, `PUT /admin/quota` |
    | `credentials.write` + `models.write` + `settings.write` | `PUT /admin/config` |
    | `keys.manage` | `GET/POST /admin/keys`, `DELETE /admin/keys/:id` (own keys) |
    | `users.manage` | `GET/POST /admin/users`, `PUT /admin/users/:id`, `GET/POST /admin/roles`, `PUT/DELETE /admin/roles/:id`, `GET /admin/permissions` |

  - DTOs in `hub-api`:
    - `LoginRequest`, `LoginResponse`, `MeResponse`
    - `ApiKeyPayload { id, name, prefix, created_at_ms, last_used_at_ms, expires_at_ms, revoked_at_ms, roles, permissions }`
    - `CreateApiKeyRequest { name, expires_at_ms, roles, permissions }`, `CreateApiKeyResponse { key, record }`
    - `UserPayload { id, username, is_active, last_login_at_ms, roles, permissions }`
    - `CreateUserRequest`, `UpdateUserRequest { is_active, password, roles, permissions }` (all optional)
    - `RolePayload { id, name, permissions }`, `RoleRequest { name, permissions }`
    - `PermissionCatalogue { names }`

- [ ] **Step 1: Failing tests** in `auth_admin.rs` (real `AuthService`, in-memory repo):
  - `admin_without_session_is_401`
  - `login_sets_cookie_and_me_works_with_cookie_and_bearer`
  - `logout_invalidates_the_session`
  - `permission_map_is_enforced`: a user with only `usage.read` gets 200 on `/admin/requests/recent` and 403 on `PUT /admin/models`.
  - `login_is_rate_limited_per_username_and_ip`:
    - 5 bad tries for `admin` → the 6th try with the right password is 429.
    - 5 bad tries on unknown names from one IP → 429 for a 7th name from that IP.
  - `unknown_user_and_bad_password_bodies_match`
  - `key_creation_respects_owner_and_secret_shown_once`: `POST /admin/keys` returns `sk-hub-…`; `GET /admin/keys` has only the prefix.
  - `user_without_users_manage_cannot_list_users`
  - `healthz_needs_no_auth`
- [ ] **Step 2:** Run `cargo test -p hub --test auth_admin`. FAIL.
- [ ] **Step 3: Implement.** Regenerate the OpenAPI snapshot and run `bun run gen:api` (web types only; pages come in Task 9).
- [ ] **Step 4:** Green:
  - `cargo test --workspace`
  - `mise run test:pg`
  - `mise run test` (layout test: the healthcheck uses `/healthz`)
  - web `check:api`
- [ ] **Step 5: Commit.** `feat(hub)!: protect admin routes with sessions and permissions`

### Task 7: Usage scoped to the caller

**Files:**
- Modify `application/ports/request_log_read.rs`, `adapters/storage/{pg/request_log.rs,memory.rs}`, `application/use_cases/admin.rs` (`GetRecentRequests`, `GetUsageSummary`), `frameworks/admin.rs`, `hub-api`.
- Tests in `pg_request_log.rs` and `auth_admin.rs`.

**Interfaces:**
- `pub struct RequestScope { pub user_id: Option<i64>, pub api_key_id: Option<i64> }`. `None` means no filter.
- `recent(limit, offset, scope)` and `summarize(from_ms, to_ms, scope)` take a scope; the other read methods are unchanged.
- The handlers build the scope:
  - `user_id = Some(caller.user_id)` unless the caller has `usage.read_all`.
  - `api_key_id` comes from the query `?key=<id>`.
- `RecentRequest` DTO gains `api_key_id`.

- [ ] **Step 1: Failing tests.**
  - pg: `recent_and_summary_filter_by_user_and_key`
  - auth_admin: `usage_read_sees_only_own_requests` and `usage_read_all_sees_all`
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement.** SQL: `WHERE ($n::bigint IS NULL OR user_id = $n)`, the same for the key. Run `db:prepare`.
- [ ] **Step 4:** Green:
  - `cargo test --workspace`
  - `mise run test:pg`
  - snapshot + `gen:api`
- [ ] **Step 5: Commit.** `feat(hub): scope request and usage views to the caller`

### Task 8: Startup wiring, bootstrap admin, dev env, docs

**Files:**
- Modify `crates/hub/src/main.rs`, `crates/hub/tests/startup.rs`, `docker-compose.yml`, `docker-compose.override.yml`, `mise/tasks/_lib.sh` (`require_prod_env` adds the two admin vars), `mise/tasks/tests/*`.
- Modify `.env.example`, `CLAUDE.md`, `docs/specs/provider-config.md`, `docs/proxy-usage.md` (clients use a virtual key).

**Interfaces:**
- `main.rs`:
  - Builds `PgAuthRepository`, `Argon2Hasher`, `RandomTokens` and `AuthService`.
  - Runs `BootstrapAdmin::run(env LLM_HUB_ADMIN_USERNAME, env LLM_HUB_ADMIN_PASSWORD)` after migrate, before the listener. On error, `fail(e)`.
  - Logs `created admin user '<name>'` when it creates one.
- Dev override:
  - `LLM_HUB_ADMIN_USERNAME: ${LLM_HUB_DEV_ADMIN_USERNAME:-admin}`
  - `LLM_HUB_ADMIN_PASSWORD: ${LLM_HUB_DEV_ADMIN_PASSWORD:-admin}`
- Base compose passes both through as `${VAR:-}`.

- [ ] **Step 1: Failing tests.**
  - pg-gated binary test `refuses_to_start_with_no_users_and_no_admin_env`: runs `CARGO_BIN_EXE_llm-hub` with a fresh `#[sqlx::test]` database URL; expects exit 1 and stderr containing `LLM_HUB_ADMIN_USERNAME`.
  - Shell: `prod:docker:up refuses without LLM_HUB_ADMIN_USERNAME/PASSWORD`.
- [ ] **Step 2:** FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** Green:
  - `cargo test --workspace`
  - `mise run test:pg`
  - `mise run test`
  - Manual: `mise run local:docker:down && mise run local:docker:up`, then:
    - `curl -s -c /tmp/c -H 'content-type: application/json' -d '{"username":"admin","password":"admin"}' http://127.0.0.1:8788/auth/login` → 200
    - `curl -s -b /tmp/c http://127.0.0.1:8788/admin/status` → JSON
    - unauthenticated `/admin/status` → 401
  - Record the results in the ledger.
- [ ] **Step 5: Commit.** `feat(hub): bootstrap the first admin and wire auth at startup`

### Task 9: Web — login, keys, users & roles, key filter

**Files:**
- Create `apps/web/src/routes/{login.tsx,keys.tsx,users.tsx}` + tests and `apps/web/src/auth/{session.ts,AuthGate.tsx}`.
- Modify `api/client.ts` (`credentials: "same-origin"`), `api/errors.ts`, `api/queries.ts`, `router.tsx`, `components/{RootLayout.tsx,AppSidebar.tsx}`, `routes/requests.tsx`, `vite.config.ts` (proxy `/auth`).

**Interfaces:**
- `/ui/login`, outside `RootLayout`: a form with username/password. On success it navigates to the `redirect` search param or `/status`. On 429 it shows "Too many attempts, try again later".
- `AuthGate` wraps `RootLayout`:
  - It calls `GET /auth/me`.
  - On 401 it navigates to `/login?redirect=<current>`.
  - Any query or mutation that ends with `ApiRequestError.status === 401` does the same (a react-query `QueryCache`/`MutationCache` `onError` in `app.tsx`).
- Sidebar:
  - It shows "Keys" (`keys.manage`) and "Users & Roles" (`users.manage`), hidden without the permission.
  - It has a footer with the username and "Sign out" (`POST /auth/logout` → `/login`).
- Keys page:
  - A table: name, prefix, created, last used, expires, status, actions.
  - Create dialog: name, optional expiry date, role multi-select, permission multi-select from `GET /auth/me` permissions, free-text model globs added as `llm.invoke:<glob>`.
  - The secret is shown once in a dialog with a copy button and the text "This key is shown only once."
  - Revoke has a confirm.
- Users & Roles page: a users table (create, activate/deactivate, reset password, roles/permissions) and a roles table (create, edit permissions, delete; `admin` cannot be deleted).
- Requests page: a "Key" select (from `GET /admin/keys`) sets `?key=`.

- [ ] **Step 1: Failing tests (vitest, `renderApp` + `fakeFetch`):**
  - `login.test.tsx`: a successful login redirects; a 401 shows "Wrong username or password"; a 429 shows the rate-limit text.
  - `authGate.test.tsx`: `/auth/me` 401 → login page.
  - `keys.test.tsx`: create shows the secret once and the list shows the prefix only; the request body has `permissions: ["llm.invoke:glm-*"]`; revoke sends `DELETE`.
  - `users.test.tsx`: deactivate sends `{ is_active: false }`; the `admin` role has no delete button.
  - `sidebar` test: no Keys link without `keys.manage`.
  - Update existing tests' fake routes with a `GET /auth/me` admin response (a shared fixture in `test/renderApp.tsx`).
- [ ] **Step 2:** Run `bun run test`. FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `bun run check:api && bun run typecheck && bun run lint && bun run test` green.
- [ ] **Step 5: Commit.** `feat(web): add login, API keys and users pages`

### Task 10: TUI login

**Files:** Create `crates/hub-tui/src/session.rs`. Modify `client.rs`, `app.rs`, `ui.rs`, `main.rs`.

**Interfaces:**
- `session.rs`:
  - `pub struct SavedSession { pub server_url: String, pub token: String }`
  - `pub fn path() -> PathBuf` (`$HOME/.config/llm-hub/tui.toml`)
  - `pub fn load(path: &Path) -> Option<SavedSession>`
  - `pub fn save(path: &Path, s: &SavedSession) -> io::Result<()>`: writes `server_url = "…"\ntoken = "…"\n`, mode `0600` (set with `OpenOptions` + `std::os::unix::fs::OpenOptionsExt::mode` on unix); the parent dir is created `0700`.
  - `pub fn clear(path)`.
- `AdminClient`:
  - `with_token(base_url, token: Option<String>)`
  - `login(username, password) -> Result<String /*token*/, ClientError>`
  - `logout()`
  - Every request sets `Authorization: Bearer <token>` when present.
- `AppMode` gains `Login(LoginForm { server_url, username, password, focus, error })`:
  - Shown at startup when there is no saved session or `get_status` returns 401.
  - Also shown on any later 401.
  - The URL defaults to the saved one, else `CLI_ROUTER_PROXY_URL`, else `http://127.0.0.1:8787`.
  - Enter submits; Tab moves focus; the password is masked.
  - A key on the Status view logs out (`L`).

- [ ] **Step 1: Failing tests.**
  - session: `save_then_load_round_trips`, `saved_file_is_0600`, `load_ignores_garbage`.
  - app: `startup_without_session_shows_login`, `status_401_returns_to_login`, `login_submit_stores_token` (a fake client).
  - client: `requests_carry_bearer_token` (a tiny `std::net::TcpListener` server that captures the request).
- [ ] **Step 2:** Run `cargo test -p hub-tui`. FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `cargo test --workspace` green; `cargo clippy --workspace --all-targets --features hub/pg-tests -- -D warnings` clean.
- [ ] **Step 5: Commit.** `feat(hub-tui): log in to the hub and keep the session`
