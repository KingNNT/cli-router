# Proxy in Docker: proxy + Caddy containers

Status: draft for review
Date: 2026-12-12
Builds on: `2026-12-12-proxy-web-ui-design.md` (branch `feature/proxy-web-ui`, PR #34). This
design **replaces** that spec's "Serving" decision (approach A, SPA embedded in the
proxy binary).

## Intent

Running the proxy and its web UI should take one command, in every environment. Today
prod is a LaunchAgent / systemd unit running a `cargo install`ed binary with the UI
embedded at compile time. Dev needs two terminals (`dev:proxy` then `dev:web`), and
forgetting the first gives Vite `ECONNREFUSED`. The user wants the application dockerized:
the backend and the web UI in separate containers behind a Caddy reverse proxy, using
the same compose/port layout as their `fullstack-monorepos` repo, started with
`mise run local:docker:up` (dev) or `mise run prod:docker:up` (the real service).

## Decisions (made with the user)

- Docker is the way to run the proxy and its UI in **every** environment. It replaces the
  LaunchAgent/systemd service in prod and `dev:proxy` + `dev:web` in dev.
- The prod stack **replaces** the current prod proxy: same port (8787), same data
  (`~/.local/share/cli-router/proxy.db`, `pricing.db`). Claude Code, OpenCode and
  proxy-tui keep calling `http://127.0.0.1:8787` unchanged.
- Approach **B**: two containers.
  - `proxy`: the Rust daemon, API only.
  - `caddy`: the single entrypoint. It serves the built web UI itself and reverse-proxies
    everything else to `proxy`.

  Dev adds a third container, `web` (Vite with HMR), and Caddy forwards `/ui` to it.
- Follow the Docker layout of the user's `fullstack-monorepos` repo:
  - A root `docker-compose.yml` (base: the images that run for real) and
    `docker-compose.override.yml` (dev: `dev` build targets, bind-mounted source, host
    UID/GID).
  - One Dockerfile per app with `dev` → `builder` → `runner` stages.
  - Host ports never in base/override. Each published port lives in
    `.docker/compose/ports/<service>.yml` as
    `127.0.0.1:${HOST_MACHINE_<SERVICE>_PORT}:<fixed container port>`.
  - Defaults go in `mise.toml` `[env]`. `false` in `mise.local.toml` unpublishes a port.
  - The up task adds only the port files whose variable is set.
- Two stacks on this machine:
  - `local:docker:*` = base + override + ports, i.e. **dev** (dev DB, port 8788, hot
    reload), exactly as in `fullstack-monorepos`.
  - `prod:docker:*` = base + ports only: the **real service** that replaces the
    LaunchAgent (prod DB, port 8787).

## Goals

- `mise run prod:docker:up` starts the real service; `mise run local:docker:up` starts
  dev. No second terminal, and no host bun/cargo needed to run either.
- Behaviour seen by clients is unchanged: same port, same API, streaming (SSE) works, and
  the Host guard still protects `/admin/*`.
- The UI is served by Caddy, so the proxy binary no longer embeds it.

## Non-goals

- Remote/LAN access. Ports are published on `127.0.0.1` only, and there is still no
  authentication.
- Containerizing `proxy-tui` or `analysis`. They are terminal apps, and `analysis` reads
  OpenCode/Claude Code/Codex files on the host. They stay `cargo install`ed binaries.
- Publishing images to a registry. Images are built locally.
- Fast Rust edit-compile loops inside the container. The dev proxy rebuilds on change
  (`cargo watch`), but on macOS that is slower than a host build. Proxy logic is still
  best iterated with `cargo test`.

## Anti-goals (would make this a failure even if it runs)

- Two proxies writing the same SQLite file or refreshing the same OAuth token. The
  LaunchAgent and the container must never run at the same time.
- Losing or forking data. Prod keeps using the existing DB in place: no copy, no
  migration of stored paths.
- Exposing the admin API beyond the machine. Docker on Linux bypasses host firewalls when
  publishing on `0.0.0.0`.
- Breaking SSE streaming or long-running LLM requests through Caddy (buffering,
  timeouts, body limits).

## Constraints found in the code

| Fact | Where | Consequence |
|---|---|---|
| The listener is hardcoded to `127.0.0.1:{port}` | `crates/proxy/src/main.rs:301` | Unreachable from Caddy inside a container. The bind host must become configurable. |
| The port comes from the DB (`settings.port`), not a flag | `main.rs:125` | Inside the container the proxy must listen on a fixed port whatever the DB says (dev DB says 8788, prod 8787). |
| The DB stores an **absolute host path** for `pricing_db` (e.g. `/Users/<you>/.local/share/cli-router/pricing.db`); the daemon reads it at startup. `proxy_db` is stored but unused: the daemon opens `--db` for both config and logs | `settings` table, `main.rs:59-73,98` | The container must see the data at the same absolute path. |
| `--db` defaults to `$HOME/.local/share/cli-router/proxy.db` | `main.rs:37-46` | `HOME` inside the container must equal the host's `HOME`. |
| Codex auth and the OpenAI import read `~/.codex/auth.json` | `adapters/oauth/openai.rs`, `token_refresh.rs`, `builder.rs` | `~/.codex` must be mounted. |
| The dev DB lives under the prod data dir (`…/cli-router/dev/proxy.db`), port 8788 | `mise/tasks/dev/init` | One data mount covers both environments. |
| The Host guard checks `Host` / authority for loopback | `frameworks/host_guard.rs` | Caddy must pass the client's Host through (its default). Clients use `localhost`/`127.0.0.1`, so it still passes. |
| `proxy.db` runs in WAL mode | `adapters/storage/schema.rs:250` | On macOS the container reaches it through Docker Desktop file sharing, where WAL shared memory and locks are not reliably shared with host processes. While the container runs, only the container may open `proxy.db`. |
| Daily usage buckets use SQLite `'localtime'` | `sqlite_request_log.rs:298` | The container needs the host's timezone and `tzdata`, or daily usage silently switches to UTC. |
| `analysis` writes `pricing.db` on the host; the proxy only reads it | `shared` `open_writable` / `open_readonly` | A host write during a container read happens across the file-sharing boundary. |

## Design

### Files

```
docker-compose.yml                 base: proxy (runner) + caddy (runner), no ports
docker-compose.override.yml        dev: name cli-router-dev, dev targets, web, bind mounts
.docker/compose/ports/caddy.yml    127.0.0.1:${HOST_MACHINE_CADDY_PORT}:80
.docker/caddy/Caddyfile            one file; the UI handler is picked by UI_MODE
crates/proxy/Dockerfile            dev | builder | runner
apps/web/Dockerfile                dev (Vite) | builder (bun build) | runner (Caddy + dist)
.dockerignore                      target/, node_modules/, dist/, .worktrees/, .superpowers/
```

`mise.toml` `[env]`:

- `HOST_MACHINE_CADDY_PORT = 8788` (dev)
- `HOST_MACHINE_PROD_CADDY_PORT = 8787` (prod)

`mise.local.toml.example` documents `false` / another number, as in `fullstack-monorepos`.

### Images

**`crates/proxy/Dockerfile`** (build context: the repo root):

- `dev`: the official Rust image using the toolchain from `rust-toolchain.toml`, plus
  `cargo-watch` and `sqlite3`. It runs `cargo watch -x 'run -p proxy -- --db $DB'`. The override
  bind-mounts the checkout over `/app` and keeps the cargo registry and `target/` in named
  volumes. The host's macOS `target/` must never be used.
- `builder`: `cargo build --release -p proxy` with BuildKit cache mounts.
- `runner`: `debian:bookworm-slim` + `ca-certificates`, `tzdata`, `curl` (healthcheck) and
  `sqlite3` (in-container DB helpers below), plus the `cli-router-proxy` binary.

**`apps/web/Dockerfile`** (build context: the repo root):

- `dev`: `oven/bun` running `bun run dev --host 0.0.0.0 --port 5173`. Dependencies are
  baked into the image. The override bind-mounts `apps/web` and masks `node_modules` with
  an anonymous volume (the same trick as `fullstack-monorepos`), so host macOS binaries
  never mix with the container's.
- `builder`: `bun install --frozen-lockfile && bun run build`.
- `runner`: `caddy:2-alpine` with `dist/` at `/srv/ui` and the Caddyfile. This **is** the
  `caddy` service in the base file.

In dev the `caddy` service is built from the same `runner` stage (it still serves the
Caddyfile). Only `UI_MODE` changes, so it proxies `/ui` to `web:5173`.

### Caddyfile (one file, behaviour switched by env)

```
{
  auto_https off
  admin off
}
:80 {
  redir / /ui/ 302
  redir /ui /ui/ 308
  @foreign_ui {
    path /ui /ui/*
    not host localhost 127.0.0.1 [::1]
  }
  respond @foreign_ui "forbidden host" 403
  handle /ui/* {
    # UI_MODE=static: file_server from /srv/ui with SPA fallback (base)
    # UI_MODE=vite:   reverse_proxy web:5173 (override)
    import ui_{$UI_MODE}
  }
  handle {
    reverse_proxy proxy:8787 {
      flush_interval -1
    }
  }
}
```

- **`/ui` Host guard:** a non-loopback Host on `/ui` gets the same 403 the proxy gives on `/admin`, so client-visible behaviour is unchanged. Host matching ignores the port.
- **Redirects:** `/` → `/ui/` and `/ui` → `/ui/` are new conveniences. Today `/` is a 404 and `/ui` serves the index directly.
- **Prod UI:** `root /srv`. A missing path whose last segment contains a dot returns 404, not the SPA (this needs an explicit matcher before `try_files`). Otherwise `try_files {path} /ui/index.html`, then `file_server`.
  This keeps the current cache headers: `Cache-Control: public, max-age=31536000,
  immutable` for `/ui/assets/*`, and `no-cache` for everything else. It also keeps the
  current asset behaviour: a missing path that has an extension returns 404, not the SPA.
- **Dev UI:** `reverse_proxy web:5173`, which handles the Vite HMR websocket.
- `flush_interval -1` keeps SSE unbuffered. Caddy has no default request-body limit or
  response timeout, so long LLM calls are not cut off.
- Caddy forwards the original `Host`, so the proxy's guard sees `localhost:<host port>` /
  `127.0.0.1:<host port>`.
- Container ports are fixed: Caddy 80, proxy 8787, Vite 5173. Only the host port varies.

### Compose

**`docker-compose.yml` (base = prod):**

- `name: cli-router`.
- `proxy`:
  - `target: runner`.
  - `environment`: `HOME=${HOME}`, `CLI_ROUTER_BIND=0.0.0.0`, `CLI_ROUTER_PORT=8787`,
    `CLI_ROUTER_CONTAINER=1`, `TZ=${TZ}`, `RUST_LOG` passed through when set.
  - `user: "${HOST_UID:-1000}:${HOST_GID:-1000}"`, so files written on Linux keep the
    host owner.
  - Volumes:
    - `${HOME}/.local/share/cli-router:${HOME}/.local/share/cli-router`
    - `${HOME}/.codex:${HOME}/.codex`
  - `restart: unless-stopped`. This replaces LaunchAgent `KeepAlive`; Docker Desktop must
    be set to start at login.
  - A healthcheck: `curl -fsS -H 'Host: localhost' http://127.0.0.1:8787/admin/status`.
  - No `--db`: the default `$HOME/.local/share/cli-router/proxy.db` is the prod DB.
- `caddy`:
  - `target: runner` of `apps/web/Dockerfile`, `UI_MODE=static`.
  - Depends on a healthy `proxy`; `restart: unless-stopped`.
- No `ports:` anywhere. `proxy` is reachable only on the compose network.

**`docker-compose.override.yml` (dev):**

- `name: cli-router-dev`, so plain `docker compose up` and `local:docker:up` never touch
  the prod project.
- `proxy`:
  - `target: dev`.
  - `DB=${HOME}/.local/share/cli-router/dev/proxy.db`.
  - The checkout bind-mounted at `/app`, named volumes for the cargo registry and
    `target/`.
  - `restart: "no"`.
- `web`:
  - `target: dev`, with `apps/web` bind-mounted and `node_modules` masked.
  - `user: ${HOST_UID}:${HOST_GID}`.
- `caddy`: `UI_MODE=vite`, depends on `web`.

**`.docker/compose/ports/caddy.yml`:** `127.0.0.1:${HOST_MACHINE_CADDY_PORT}:80`. Only
Caddy is published, on loopback only.

**Assembling files** (the same loop as `fullstack-monorepos` `local:docker:up`):

- Dev: `COMPOSE_FILE=docker-compose.yml:docker-compose.override.yml` plus each
  `.docker/compose/ports/<svc>.yml` whose `HOST_MACHINE_<SVC>_PORT` is set.
- Prod: `COMPOSE_FILE=docker-compose.yml` plus the same port files. Before the loop the
  task sets `HOST_MACHINE_CADDY_PORT=$HOST_MACHINE_PROD_CADDY_PORT`.

The tasks export `HOST_UID`, `HOST_GID`, `TZ` and `HOME`. `TZ` is usually unset on macOS,
so the task derives it from the `/etc/localtime` symlink (e.g. `Asia/Ho_Chi_Minh`) and
fails loudly if it can't.

### Proxy code changes

- **Bind host and port:** read `CLI_ROUTER_BIND` (default `127.0.0.1`) when building the
  listen address, and `CLI_ROUTER_PORT`, which overrides `settings.port` when set. In the
  container the port is pinned by compose, so a port saved through the UI or TUI cannot
  desync the proxy from Caddy. The host install path keeps today's behaviour. An env var rather than a new
  CLI flag, per the "interactive vs scripted" rule; the existing `--db` flag stays.
- **Remove the embedded UI:**
  - Delete `frameworks/web_ui.rs` and its route/guard wiring.
  - Delete `tests/web_ui.rs` (it holds the `/ui` host-guard tests too).
  - Remove the `rust-embed` dependency and its `rust-style.md` row.
  - Keep the `.gitignore` entries for `apps/web/{node_modules,dist}`.
  - The Host guard stays on `/admin/*`.
- **Container awareness (wire change):** `StatusResponse` gains `managed_by_container:
  bool`, true when `CLI_ROUTER_CONTAINER=1`. This means a change to the `proxy-admin-api`
  DTO, the OpenAPI snapshot, `apps/web/openapi.json` and the generated schema.
  proxy-tui ignores the field.
- **Settings screen:** when `managed_by_container` is true, port and DB paths are shown
  read-only with "managed by the Docker setup" (the server would ignore a saved port
  anyway). The builder writes the exact copy.

### mise tasks

New, under `mise/tasks/`, mirroring `fullstack-monorepos`:

| Task | Does |
|---|---|
| `local:docker:up` | Dev preflight, then assemble files (base + override + ports), then `docker compose up --build --renew-anon-volumes --wait`, then print the URL |
| `local:docker:down` / `logs` / `clean` | `compose down` / `logs -f` / `down -v --rmi local` for the dev project (`clean` drops only the dev cargo/target volumes, never host data) |
| `prod:docker:up` | Prod preflight, then assemble files (base + ports, prod port), then `docker compose up -d --build --wait` |
| `prod:docker:down` / `logs` / `status` / `restart` | `down` / `logs -f` / `ps` plus a curl of `/admin/status` / `restart proxy` for the prod project |

Preflight for `prod:docker:up`:

1. Docker daemon reachable, else: error "start Docker Desktop".
2. No LaunchAgent/systemd unit for the proxy loaded, else error with the exact command to
   remove it (`mise run prod:service:uninstall`).
3. The prod host port is free or held by the `cli-router` project.
4. The prod DB exists, or warn that a fresh one will be created.

Preflight for `local:docker:up`: Docker reachable, the dev DB exists (else "run
`mise run dev:init`"), and the dev host port is free or held by `cli-router-dev`.

**Host processes and the live DB.** While a stack is up, only its container opens that
stack's `proxy.db`:

- `dev:init` / `dev:reset`: if the prod stack is up, clone with
  `docker compose exec proxy sqlite3 <prod db> ".backup <dev db>"`, run on the container
  side so the WAL is read safely. Otherwise use a plain host copy as today. If the dev
  stack is up, refuse (stop it with `local:docker:down` first).
- `dev:seed-requests`: runs through `docker compose exec` when the dev stack is up.
- Ad-hoc `sqlite3` on a live DB is documented as unsafe in CLAUDE.md. Use
  `docker compose exec proxy sqlite3 …`.
- `analysis` writing `pricing.db` while the proxy reads it: the risk is accepted. Pricing
  syncs are rare and user-triggered, and a failed read only makes a cost NULL. This is
  documented.

Removed or rewritten:

- Removed: `dev:proxy` (the dev container covers it, `RUST_LOG` passes through), `dev:web`, `web:build`, `prod:service:install`,
  `prod:service:restart`, `prod:service:status`, `prod:service:logs`, and
  `prod:apps:install-proxy`, `prod:apps:uninstall-proxy`.
- Kept:
  - `prod:service:uninstall`, as the one-time migration step.
  - `prod:apps:install-proxy-tui` / `install-analysis`, `dev:init` / `dev:reset` /
    `dev:paths` / `dev:seed-requests`, and `dev:proxy-tui`.
- `prod:apps:install` and `prod:deploy` are rewritten: host binaries for the TUIs, then
  `prod:docker:up`.
- Shell tests: drop `test_install_builds_web.sh`. Add tests for:
  - every `.docker/compose/ports/*.yml` publishing on `127.0.0.1` only;
  - base and override containing no `ports:`;
  - the file-assembly loop (a variable unset or `false` leaves its file out; prod uses the
    prod port);
  - `prod:docker:up` refusing when a service unit is present (stubbed
    `launchctl`/`systemctl`, the same style as `test_lib.sh`).

### Migration (one time, on this machine)

1. `mise run prod:service:uninstall` stops the LaunchAgent and leaves the DB untouched.
2. `mise run prod:docker:up`. The same DB and port, so clients notice nothing.
3. Enable "Start Docker Desktop when you sign in".

## Testing

- **Rust:**
  - `CLI_ROUTER_BIND` / `CLI_ROUTER_PORT` parsing: default, valid, invalid → clear error;
    the port override beats `settings.port`.
  - The existing suites pass after `web_ui` is removed.
- **Shell (`mise run test`):** loopback-only port publishing, preflight refusals, and
  compose config validity (`docker compose config -q`, skipped if docker is absent).
- **Smoke (scripted in the plan, run locally):**
  - `prod:docker:up` (and `local:docker:up` for the dev URL), then check:
    - `/ui/` → 200 index;
    - a hashed asset → `immutable`;
    - `/ui/usage` → 200;
    - `/admin/provider-kinds` → 200;
    - `Host: evil.example` → 403 on both `/admin/status` and `/ui/`;
    - a streamed `/v1/messages` against a stub, or check headers only, arriving
      unbuffered.
  - `down` leaves the DB byte-identical, apart from the WAL checkpoint.
- **Manual (user):** proxy-tui against 8787, an OAuth sign-in via `/ui`, and Claude Code
  through the proxy.

## Landing

This branch is stacked on PR #34 (`feature/proxy-web-ui`, unmerged). It lands as a
follow-up PR once #34 merges, or targets `feature/proxy-web-ui` until then. The #34 spec
gets a one-line "Serving superseded by 2026-12-12-proxy-docker-design.md" note. Its other
decisions stand.

## Left to the builder

- Exact Dockerfile layering and caching (cargo-chef vs cache mounts).
- Healthcheck tool in the slim image (a tiny `curl` install vs a `--healthcheck` mode).
  Prefer installing curl, since it adds no Rust code.
- Copy in the Settings screen for container-managed fields.
- Whether `local:docker:*` and `prod:docker:*` share the file-assembly helper in
  `mise/tasks/_lib.sh` (recommended).

## Open questions

None. A builder check was run; its questions are answered above. The calls made without
the user are listed in the conversation hand-off.
