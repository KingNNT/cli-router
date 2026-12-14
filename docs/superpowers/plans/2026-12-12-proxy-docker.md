# Proxy in Docker Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run the proxy and its web UI as Docker containers (proxy and Caddy, plus Vite in dev), started with `mise run local:docker:up` (dev) or `mise run prod:docker:up` (the real service, replacing the LaunchAgent).

**Architecture:** The root `docker-compose.yml` is the base and `docker-compose.override.yml` holds the dev changes. Host ports live in `.docker/compose/ports/*.yml` and are added only when their `HOST_MACHINE_*_PORT` variable is set; this is the `fullstack-monorepos` layout. Caddy is the single entrypoint. It serves the built UI (or proxies to Vite in dev) and reverse-proxies everything else to the proxy. The proxy stops embedding the UI, gains env-driven bind/port settings, and reports when a container manages it.

**Tech Stack:** Rust (axum), Docker Compose v2 + BuildKit, Caddy 2, bun/Vite, mise file tasks, bash tests.

**Spec:** `docs/superpowers/specs/2026-12-12-proxy-docker-design.md`

## Global Constraints

- Container ports are fixed: Caddy `80`, proxy `8787`, Vite `5173`. Only host ports vary.
- Host ports are published only as `127.0.0.1:${HOST_MACHINE_<SERVICE>_PORT}:<container port>`, in `.docker/compose/ports/<service>.yml`. `docker-compose.yml` and `docker-compose.override.yml` contain no `ports:`.
- `mise.toml` `[env]`: `HOST_MACHINE_CADDY_PORT = 8788` (dev) and `HOST_MACHINE_PROD_CADDY_PORT = 8787` (prod).
- Compose project names: `cli-router` (base/prod) and `cli-router-dev` (override).
- Data mounts use the host's own absolute paths: `${HOME}/.local/share/cli-router` and `${HOME}/.codex`, with `HOME=${HOME}` inside the container. The prod DB is used in place, never copied or migrated.
- New proxy env vars:
  - `CLI_ROUTER_BIND`: default `127.0.0.1`.
  - `CLI_ROUTER_PORT`: overrides `settings.port` when set.
  - `CLI_ROUTER_CONTAINER=1`: sets `StatusResponse.managed_by_container`.
  - No new CLI flags.
- While a stack is up, only its container opens that stack's `proxy.db`.
- The LaunchAgent/systemd proxy and the prod container never run at the same time.
- Caddy rules: `/ui` with a non-loopback Host gets 403 with body `forbidden host`; `/ui/assets/*` gets `Cache-Control: public, max-age=31536000, immutable` and the rest of `/ui` gets `no-cache`; a missing path under `/ui` with a dot in its last segment gets 404; other `/ui/*` paths get the SPA `index.html`; `reverse_proxy` uses `flush_interval -1`.
- Conventional Commits with no attribution lines. The pre-commit hook runs the full `cargo test` plus gitleaks, so use a 600000 ms timeout.
- `cargo build` and `cargo test` must not need bun or docker. Shell tests that need docker skip when it is absent.

## Review Focus

1. If `prod:docker:up` runs while the LaunchAgent/systemd proxy is still loaded, it must refuse and print `mise run prod:service:uninstall`. It must not start a second proxy on the same DB. Pinned in Task 6: `test_prod_up_refuses_with_service_unit`.
2. If `HOST_MACHINE_CADDY_PORT` is `false`/unset, nothing is published. `up` must say the UI and API are unreachable from the host instead of reporting success silently. Pinned in Task 6: `test_up_warns_when_nothing_published`.
3. If `TZ` is unset and `/etc/localtime` can't be resolved, the task must fail loudly, not run silently in UTC. Pinned in Task 6: `test_tz_derivation`.
4. A streamed LLM response through Caddy must arrive unbuffered. Pinned in Task 4: a `flush_interval -1` assertion in `test_docker_layout.sh`, plus Task 8 manual Claude Code check.
5. If the prod stack is up, `dev:init` must clone the prod DB on the container side, not by copying the live WAL file from the host. Pinned in Task 6: `test_dev_init_uses_container_backup_when_prod_up`.

---

### Task 1: Commit the `mise/` move and fix stale references

The working tree already has `.mise/tasks/` moved to `mise/tasks/`; this is the user's change and is not committed. `mise/tasks/test` still points at `.mise/tasks/tests`, so `mise run test` currently prints "no dir" and exits 0, passing silently.

**Files:**
- Modify: `mise/tasks/test` (`TESTS_DIR="mise/tasks/tests"`), and the comments in `mise/tasks/tests/test_lib.sh:2-3` and `CLAUDE.md:47,75` (`.mise/tasks` → `mise/tasks`)
- Stage: the rename (`git add -A .mise mise`)

- [ ] **Step 1:** Run `mise run test`. Expected now: `no mise… dir` or `no .mise/tasks/tests dir`, then exit 0 (the silent pass).
- [ ] **Step 2:** Apply the edits above. Run `grep -rn '\.mise/' mise CLAUDE.md mise.toml prek.toml .gitignore`. Expected: no matches.
- [ ] **Step 3:** Run `mise tasks | head` and `mise run test`. Expected: tasks listed, `All shell tests passed.`
- [ ] **Step 4:** Commit `chore: move mise tasks to mise/`.

### Task 2: Env-driven listen address and container flag

**Files:**
- Create: `crates/proxy/src/frameworks/listen.rs` (+ `pub mod listen;` in `frameworks/mod.rs`)
- Modify: `crates/proxy/src/main.rs:125,301`, `crates/proxy-admin-api/src/lib.rs` (`StatusResponse`), `crates/proxy/src/application/use_cases/admin.rs:40-70` (`GetStatus`)
- Regenerate: `apps/web/openapi.json` (`UPDATE_OPENAPI_SNAPSHOT=1 cargo test -p proxy --test openapi_snapshot`), then `apps/web/src/api/schema.d.ts` (the package.json generate script)

**Interfaces:**
- Produces:
  - `pub fn resolve_listen_addr(bind: Option<&str>, port: Option<&str>, db_port: u16) -> Result<SocketAddr, ListenError>`
  - `pub fn running_in_container(flag: Option<&str>) -> bool` (true only for `"1"`)
  - `StatusResponse.managed_by_container: bool` with `#[serde(default)]`
  - `GetStatus::new(read, started_at_ms, config, managed_by_container: bool)`
- `ListenError` is a thiserror enum: `InvalidBind(String)`, `InvalidPort(String)`.

- [ ] **Step 1: Failing tests in `listen.rs`:**
  - `defaults_to_loopback_and_db_port`: `(None, None, 8787)` → `127.0.0.1:8787`
  - `bind_and_port_env_override`: `(Some("0.0.0.0"), Some("8787"), 8788)` → `0.0.0.0:8787`
  - `empty_values_fall_back`: `(Some(""), Some(""), 9000)` → `127.0.0.1:9000`
  - `rejects_bad_bind`: `Some("not-an-ip")` → `InvalidBind`
  - `rejects_bad_port`: `Some("99999")` and `Some("abc")` → `InvalidPort`
  - `container_flag`: `Some("1")` → true; `None`, `Some("0")`, `Some("true")` → false
- [ ] **Step 2:** Add a test in `admin.rs` tests: `status_reports_container_flag`, which builds `GetStatus` with `true` and asserts `managed_by_container == true`.
- [ ] **Step 3:** Run `cargo test -p proxy listen status_reports_container_flag`. Expected: compile failure / FAIL.
- [ ] **Step 4:** Implement. `main.rs` reads `std::env::var("CLI_ROUTER_BIND"|"CLI_ROUTER_PORT"|"CLI_ROUTER_CONTAINER").ok()` once and passes the values in. A `ListenError` aborts startup with its message. Log the effective address at info level.
- [ ] **Step 5:** Regenerate the snapshot and schema. Then run:
  - `cargo test -p proxy`
  - `cd apps/web && bun run check:api && bun run typecheck`

  Expected: all pass. proxy-tui still builds (`cargo build -p proxy-tui`).
- [ ] **Step 6:** Commit `feat(proxy): configure listen address and container mode from env`.

### Task 3: Remove the embedded web UI from the proxy

**Files:**
- Delete: `crates/proxy/src/frameworks/web_ui.rs`, `crates/proxy/tests/web_ui.rs`
- Modify:
  - `crates/proxy/src/frameworks/mod.rs:10` and `frameworks/server.rs:19,37` (drop the module and the `.merge(build_web_ui_router())`)
  - `crates/proxy/Cargo.toml:44` and the workspace `Cargo.toml` (drop `rust-embed`)
  - `.claude/rules/rust-style.md` (drop the `rust-embed` row)

- [ ] **Step 1:** Delete and unwire. Run `cargo build --workspace`. Expected: success, with `rust-embed` gone from `Cargo.lock` (`grep -c rust-embed Cargo.lock` → 0).
- [ ] **Step 2:** Run `cargo test --workspace` and `cargo clippy --workspace -- -D warnings`. Expected: pass. `tests/host_guard.rs` still covers `/admin`.
- [ ] **Step 3:** Commit `refactor(proxy)!: stop embedding the web ui`. Body: Caddy serves `/ui` now (spec link). Footer: `BREAKING CHANGE: the proxy no longer serves /ui; run it through docker compose.`

### Task 4: Production images, base compose, Caddy

**Files:**
- Create:
  - `crates/proxy/Dockerfile` (stages `builder`, `runner`; `dev` comes in Task 5)
  - `apps/web/Dockerfile` (stages `builder`, `runner`)
  - `.docker/caddy/Caddyfile`
  - `docker-compose.yml`
  - `.docker/compose/ports/caddy.yml`
  - `.dockerignore`
  - `mise/tasks/tests/test_docker_layout.sh`
- Modify: `mise.toml` (`[env]` with the two port variables); create `mise.local.toml.example` (documents `false` / another number)

**Interfaces:**
- Produces:
  - Service names `proxy` and `caddy`.
  - Build contexts at the repo root.
  - The Caddyfile imports snippet `ui_{$UI_MODE}` with snippets `(ui_static)` and `(ui_vite)`.
  - Compose reads `HOME`, `TZ`, `HOST_UID`, `HOST_GID`, `RUST_LOG`.

- [ ] **Step 1: Failing shell test `test_docker_layout.sh`** (plain bash + grep, in the style of `test_lib.sh`). Assertions:
  - `docker-compose.yml` has no `ports:`.
  - `docker-compose.yml` contains `name: cli-router`, `CLI_ROUTER_BIND: 0.0.0.0`, `CLI_ROUTER_PORT: "8787"`, `CLI_ROUTER_CONTAINER: "1"`, and both `${HOME}/.local/share/cli-router:${HOME}/.local/share/cli-router` and `${HOME}/.codex:${HOME}/.codex`.
  - Every `.docker/compose/ports/*.yml` line with `ports` entries matches `"127.0.0.1:\${HOST_MACHINE_[A-Z_]*_PORT}:[0-9]+"`.
  - The Caddyfile contains `flush_interval -1`, `auto_https off`, `forbidden host`, `immutable`, and `reverse_proxy proxy:8787`.
  - If `docker` exists: `HOME=$HOME TZ=UTC docker compose -f docker-compose.yml -f .docker/compose/ports/caddy.yml config -q` succeeds with `HOST_MACHINE_CADDY_PORT=8799`.
- [ ] **Step 2:** Run `bash mise/tasks/tests/test_docker_layout.sh`. Expected: FAIL (files missing).
- [ ] **Step 3:** Write the files per the spec's "Images", "Caddyfile" and "Compose → base" sections.
  - **Proxy:** `runner` = `debian:bookworm-slim` with `ca-certificates tzdata curl sqlite3`. The healthcheck is `curl -fsS -H 'Host: localhost' http://127.0.0.1:8787/admin/status`.
  - **Caddy:** `depends_on: proxy: condition: service_healthy`; both services use `restart: unless-stopped`.
  - **`.dockerignore`:** `target/`, `**/node_modules/`, `apps/web/dist/`, `.worktrees/`, `.superpowers/`, `.git/`, `.env`.
- [ ] **Step 4:** Run `bash mise/tasks/tests/test_docker_layout.sh` → PASS. Then run `docker build -f crates/proxy/Dockerfile --target runner .` and `docker build -f apps/web/Dockerfile --target runner .`. Both must succeed.
- [ ] **Step 5: Isolated smoke.** Never mount the real prod data while the LaunchAgent runs. Run it with a temp HOME:

  ```bash
  T=$(mktemp -d); mkdir -p "$T/.local/share/cli-router" "$T/.codex"
  sqlite3 ~/.local/share/cli-router/proxy.db ".backup $T/.local/share/cli-router/proxy.db"
  HOME=$T TZ=UTC HOST_UID=$(id -u) HOST_GID=$(id -g) HOST_MACHINE_CADDY_PORT=8799 \
    COMPOSE_PROJECT_NAME=cli-router-smoke \
    docker compose -f docker-compose.yml -f .docker/compose/ports/caddy.yml up -d --build --wait
  ```

  Check with curl:
  - `/ui/` → 200 `text/html`
  - one `/ui/assets/*.js` → 200 with `immutable`
  - `/ui/usage` → 200
  - `/ui/assets/nope.js` → 404
  - `/admin/provider-kinds` → 200 JSON
  - `/admin/status` → `managed_by_container: true`
  - `-H 'Host: evil.example'` on `/admin/status` and `/ui/` → 403

  Then `docker compose … down` and `rm -rf "$T"` (the temp dir only). Record the output in the report.
- [ ] **Step 6:** Commit `feat(docker): add proxy and caddy images with base compose`.

### Task 5: Dev override (cargo watch + Vite through Caddy)

**Files:**
- Modify: `crates/proxy/Dockerfile` (add the `dev` stage first), `apps/web/Dockerfile` (add the `dev` stage first)
- Create: `docker-compose.override.yml`
- Modify: `mise/tasks/tests/test_docker_layout.sh` (override assertions)

- [ ] **Step 1: Failing assertions** in `test_docker_layout.sh`:
  - The override has no `ports:`.
  - It contains `name: cli-router-dev` and `UI_MODE: vite`.
  - It contains `target: dev` for `proxy` and `web`.
  - It contains `DB: ${HOME}/.local/share/cli-router/dev/proxy.db`.
  - `user: "${HOST_UID:-1000}:${HOST_GID:-1000}"` appears for `proxy` and `web`.
  - Named volumes exist for the cargo registry and the proxy `target`.
  - An anonymous volume masks `/app/apps/web/node_modules`.
  - If docker exists: `config -q` passes with base + override + ports.
- [ ] **Step 2:** Run the test → FAIL. Implement per the spec's "Images" (`dev` stages) and "Compose → override" sections.
  - **Proxy `dev`:** the Rust image matching `rust-toolchain.toml`, plus `cargo-watch` and `sqlite3`. `CMD cargo watch -x "run -p proxy -- --db $DB"`, with `CARGO_TARGET_DIR=/cargo-target` (a named volume).
  - **Web `dev`:** `oven/bun`, dependencies baked in, `CMD bun run dev --host 0.0.0.0 --port 5173`.
  - **Override:** `restart: "no"` for `proxy`.
- [ ] **Step 3:** Run the test → PASS.
- [ ] **Step 4: Dev smoke**, needing the dev DB (`mise run dev:init` if `~/.local/share/cli-router/dev/proxy.db` is missing). Start it with `HOST_MACHINE_CADDY_PORT=8788 HOST_UID=$(id -u) HOST_GID=$(id -g) TZ=UTC docker compose -f docker-compose.yml -f docker-compose.override.yml -f .docker/compose/ports/caddy.yml up --build --wait`. Then check:
  - `curl -s -H 'Host: localhost' http://127.0.0.1:8788/ui/` contains `/@vite/client`;
  - `/admin/status` → 200.

  Then `down`. Record the output.
- [ ] **Step 5:** Commit `feat(docker): add dev override with cargo watch and vite`.

### Task 6: mise docker tasks, preflights, DB helpers

**Files:**
- Modify: `mise/tasks/_lib.sh`. Add:
  - `compose_files <dev|prod>` (prints the `COMPOSE_FILE` value)
  - `export_docker_env` (exports `HOST_UID`, `HOST_GID`, `HOME`, and `TZ` derived from `/etc/localtime` when unset)
  - `service_unit_loaded` (returns 0 if the LaunchAgent/systemd proxy is loaded, using the existing `SERVICE_*` vars)
  - `stack_running <cli-router|cli-router-dev>`
- Create:
  - `mise/tasks/local/docker/{up,down,logs,clean}`
  - `mise/tasks/prod/docker/{up,down,logs,status,restart}`
  - `mise/tasks/tests/test_docker_tasks.sh`
- Modify:
  - `mise/tasks/dev/init`, `mise/tasks/dev/reset`, `mise/tasks/dev/seed-requests` (the live-DB rules)
  - `mise/tasks/prod/apps/install`, `mise/tasks/prod/deploy` (TUIs on the host, then `prod:docker:up`)
- Delete:
  - `mise/tasks/dev/proxy`, `mise/tasks/dev/web`, `mise/tasks/web/build`
  - `mise/tasks/prod/service/{install,restart,status,logs}`
  - `mise/tasks/prod/apps/{install-proxy,uninstall-proxy}`
  - `mise/tasks/tests/test_install_builds_web.sh`
- Keep: `prod:service:uninstall` (the migration step).

**Interfaces:**
- Consumes: the compose files and port files from Tasks 4–5.
- Produces: the task names in the spec table. `prod:docker:up` and `local:docker:up` print the URL `http://127.0.0.1:<port>/ui/`.

- [ ] **Step 1: Failing tests in `test_docker_tasks.sh`.** Stub `docker`, `launchctl`, `systemctl`, `readlink` and `lsof` as functions or PATH shims that log their arguments. Tests:
  - `test_compose_files_dev`: with `HOST_MACHINE_CADDY_PORT=8788`, the output is `docker-compose.yml:docker-compose.override.yml:.docker/compose/ports/caddy.yml`.
  - `test_compose_files_prod`: with `HOST_MACHINE_PROD_CADDY_PORT=8787`, the output is `docker-compose.yml:.docker/compose/ports/caddy.yml`, and `HOST_MACHINE_CADDY_PORT` becomes `8787`.
  - `test_compose_files_unset`: with `HOST_MACHINE_CADDY_PORT=` (mise `false` unsets it), no port file is included.
  - `test_up_warns_when_nothing_published`: with no port file included, the up task prints a warning containing `not published` and still starts.
  - `test_tz_derivation`:
    - `TZ` unset and the `readlink` stub returning `/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh` → `TZ=Asia/Ho_Chi_Minh`;
    - `readlink` failing → non-zero exit with `cannot determine timezone`;
    - `TZ` preset → kept.
  - `test_prod_up_refuses_with_service_unit`: with the unit "loaded", `prod:docker:up` exits non-zero, prints `mise run prod:service:uninstall`, and never calls `docker compose up`.
  - `test_local_up_requires_dev_db`: a missing dev DB → non-zero exit with `mise run dev:init`.
  - `test_dev_init_uses_container_backup_when_prod_up`: with `stack_running cli-router` true, `dev:init` calls `docker compose -p cli-router exec -T proxy sqlite3 <prod db> ".backup <dev db>"` and does not `cp` the prod DB.
  - `test_dev_init_refuses_when_dev_up`: with `stack_running cli-router-dev` true, it exits non-zero with `local:docker:down`.
- [ ] **Step 2:** Run `mise run test` → FAIL.
- [ ] **Step 3:** Implement.
  - `local:docker:up`: `export_docker_env`; `COMPOSE_FILE=$(compose_files dev)`; preflight; `docker compose up --build --renew-anon-volumes --wait -d`.
  - `prod:docker:up`: the same with `prod`, no `--renew-anon-volumes`, plus a preflight for the service unit, the port being free or held by `cli-router`, and the prod DB existing (warn if missing).
  - `clean` = `down -v --rmi local` on `cli-router-dev` only.
  - `prod:docker:status` = `ps` plus `curl -fsS -H 'Host: localhost' http://127.0.0.1:$HOST_MACHINE_PROD_CADDY_PORT/admin/status`.
- [ ] **Step 4:** Run `mise run test` → `All shell tests passed.` Run `mise tasks | grep docker` → all 9 docker tasks listed.
- [ ] **Step 5:** Commit `feat(mise): add local and prod docker tasks`, then a separate commit `chore(mise)!: remove launchagent proxy install and host web tasks` for the deletions and rewrites. Its `BREAKING CHANGE:` footer names the replacements (`prod:docker:up`, `local:docker:up`).

### Task 7: Settings screen respects container-managed fields

**Files:**
- Modify: `apps/web/src/routes/settings.tsx`, `apps/web/src/routes/settings.test.tsx`

**Interfaces:**
- Consumes: `StatusResponse.managed_by_container` (Task 2) via the existing `useStatus()`.

- [ ] **Step 1: Failing tests:**
  - `shows port and database paths read-only when the proxy runs in a container`: the status fixture has `managed_by_container: true`. The port and both path inputs are disabled. The text `managed by the Docker setup` is visible. Save sends no `port` change.
  - `keeps fields editable outside a container`: with `false`, the current behaviour (existing tests) is unchanged.
- [ ] **Step 2:** Run `cd apps/web && bun run test settings` → FAIL. Implement. Run the web gate `bun run typecheck && bun run lint && bun run check:api && bun run test && bun run build` → PASS, with no warnings.
- [ ] **Step 3:** Commit `feat(web): lock container-managed settings`.

### Task 8: Docs, superseded note, gates

**Files:**
- Modify:
  - `CLAUDE.md`: the proxy bullet (served through Caddy in Docker), Commands (`docker compose`), the mise tasks section (new/removed tasks), a "Running in Docker" note on the live-DB rule and on using `docker compose exec proxy sqlite3 …`, and Design docs (spec + plan links).
  - `docs/superpowers/specs/2026-12-12-proxy-web-ui-design.md`: add one line under "Serving": `Superseded by 2026-12-12-proxy-docker-design.md (Caddy serves /ui).`
  - `.env.example`, if `RUST_LOG` guidance needs the compose note.

- [ ] **Step 1:** Make the edits.
- [ ] **Step 2: Gates:**
  - `cargo fmt --check`
  - `cargo clippy --workspace -- -D warnings`
  - `cargo test --workspace`
  - `mise run test`
  - In `apps/web`: `bun run typecheck && bun run lint && bun run check:api && bun run test && bun run build`

  All pass. Record the tails.
- [ ] **Step 3:** Commit `docs: document running the proxy in docker`.
- [ ] **Step 4 (user, after merge, not the agent):** migration.
  1. Run `mise run prod:service:uninstall`, then `mise run prod:docker:up`.
  2. Enable "Start Docker Desktop when you sign in".
  3. Check proxy-tui against 8787, an OAuth sign-in through `/ui`, and a streamed Claude Code session through the proxy.
