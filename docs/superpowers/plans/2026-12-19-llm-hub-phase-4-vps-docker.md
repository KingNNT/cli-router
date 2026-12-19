# llm-hub Phase 4 — Production Docker for a VPS Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Run llm-hub on a VPS behind Caddy with automatic HTTPS for the user's domain, from prebuilt multi-arch images, with daily Postgres backups and a deploy doc that covers the one-time cutover.

**Architecture:** The hub and web images gain a VPS mode: a non-root, read-only hub, and Caddy with a domain site that has security headers. A self-contained `deploy/` directory holds the VPS compose file and its `.env.example`. It pulls images from GHCR, which GitHub Actions builds for amd64 and arm64. CI runs the existing gates. The local dev and local prod stacks keep working unchanged.

**Tech Stack:** Docker Compose, Caddy 2, Postgres 17, GitHub Actions (native amd64/arm64 runners, GHCR), bash shell tests (`mise run test`).

**Spec:** `docs/superpowers/specs/2026-12-19-llm-hub-design.md` (sections "Docker / VPS", "Cutover", "Testing").

## Global Constraints

- Caddy is the only service with published ports, 80 and 443 (tcp and udp). It gets automatic Let's Encrypt certificates for `LLM_HUB_DOMAIN`.
- `postgres:17` uses a volume and has no published port.
- The hub runs as non-root with a read-only root FS and a healthcheck on `/healthz`, and depends on a healthy Postgres.
- `backup` runs a scheduled `pg_dump` into a volume and keeps N days.
- The VPS compose pulls tagged images and never compiles Rust.
- Images are built by GitHub Actions for `linux/amd64` and `linux/arm64` and pushed to GHCR.
- Secrets come from a `.env` on the VPS. `.env.example` is committed; `.env` is git-ignored.
- Streaming survives Caddy (`flush_interval -1`, no response timeout).
- The deploy doc says: no Cloudflare orange-cloud proxy, DNS points straight at the VPS, copy backups off-site.
- Dev and local prod stacks keep working (`mise run local:docker:up`, `mise run test`).

## Review Focus

1. **A fresh VPS with an empty `.env` value.** `docker compose up` must fail clearly, naming the missing variable (compose `${VAR:?message}`). It must not start a hub with an empty master key or password. Pinned in Task 3 (`deploy compose refuses an unset LLM_HUB_DOMAIN`).
2. **Long streaming responses through the VPS Caddy.** Expected: no buffering and no 30 s cut. Pinned in Task 2 by the layout test that `flush_interval -1` is on the shared proxy route that both site files import.
3. **The hub container writing to its root FS.** A read-only root plus a tmpfs `/tmp` must still start, log, and run the OAuth refresh. Pinned in Task 3's manual smoke run (`/healthz` ok, a login works).
4. **`/ui` on the real domain.** The localhost-only `@foreign_ui` guard must be gone, so the SPA loads on `https://<domain>/ui/`. Pinned in Task 2's layout test.
5. **Backups that silently stop.** A failed `pg_dump` must not leave a zero-byte "latest" file or prune good dumps. Pinned in Task 3: the script writes to `*.partial` and renames on success, and it prunes only after a successful dump.

---

### Task 1: Hub image runs as a non-root user

**Files:** Modify `crates/hub/Dockerfile` (runner stage), `mise/tasks/tests/test_docker_layout.sh`.

**Interfaces:** Produces the runner image with user `llmhub` (uid/gid 10001, home `/home/llmhub`, `HOME` set). It has an empty `/home/llmhub/.codex` owned by it and `USER 10001:10001`; `CMD ["llm-hub"]` is unchanged. The local base compose keeps `user: ${HOST_UID}:${HOST_GID}` (it overrides `USER`).

- [ ] Step 1: Layout test `hub runner image runs as a non-root user`: the runner stage has `USER 10001`. Run `mise run test` and confirm it FAILS.
- [ ] Step 2: Implement it, run `mise run test` until it is green, then build `docker build --target runner -f crates/hub/Dockerfile -t llm-hub:p4 .`. Check that `docker run --rm --entrypoint id llm-hub:p4 -u` prints `10001`.
- [ ] Step 3: Commit `build(docker): run the hub image as a non-root user`.

### Task 2: Caddy site for a domain

**Files:**
- Create `.docker/caddy/routes.caddy` (the shared `/ui`, `/auth` and catch-all handlers, moved out of the Caddyfile) and `.docker/caddy/Caddyfile.vps`.
- Modify `.docker/caddy/Caddyfile` (keeps `auto_https off`, `:80`, `import routes.caddy`), `apps/web/Dockerfile` (the runner copies all three files to `/etc/caddy/`), and the layout tests.

**Interfaces:**
- `Caddyfile.vps` global options: `email {$LLM_HUB_ACME_EMAIL}` and `admin off`.
- Site `{$LLM_HUB_DOMAIN}`:
  - `import routes.caddy`
  - `header` with `Strict-Transport-Security "max-age=31536000; includeSubDomains"`, `X-Content-Type-Options nosniff`, `Referrer-Policy strict-origin-when-cross-origin`, `X-Frame-Options DENY`, `-Server`
- `UI_MODE` stays `static` in prod. The `@foreign_ui` guard is removed from both modes: admin data is protected by sessions now.

- [ ] Step 1: Layout tests:
  - `caddy routes keep flush_interval -1`
  - `no localhost-only /ui guard`
  - `vps site sets HSTS`
  - `web runner ships Caddyfile.vps`

  Run them: FAIL.
- [ ] Step 2: Implement. Validate both files with `docker run --rm -e UI_MODE=static -e LLM_HUB_DOMAIN=hub.example.com -e LLM_HUB_ACME_EMAIL=a@b.c -v $PWD/.docker/caddy:/etc/caddy:ro caddy:2-alpine caddy validate --config /etc/caddy/<file> --adapter caddyfile`; expect `Valid configuration` for both. Then run `mise run test` (green) and `mise run local:docker:up`; `/ui/` and `/auth/me` behave as before.
- [ ] Step 3: Commit `feat(caddy): add the HTTPS site for a VPS domain`.

### Task 3: `deploy/` compose for the VPS, with backups

**Files:** Create `deploy/compose.yml`, `deploy/.env.example`, `deploy/backup.sh`, `mise/tasks/tests/test_deploy_layout.sh`.

**Interfaces:**
- `deploy/compose.yml`, project name `llm-hub`. Images:
  - `ghcr.io/sofinwave/llm-hub:${LLM_HUB_VERSION:-latest}` (hub)
  - `ghcr.io/sofinwave/llm-hub-web:${LLM_HUB_VERSION:-latest}` (Caddy + UI)
- Networks:
  - `internal` (`internal: true`): postgres, hub, backup
  - `egress`: hub, so it can reach the LLM providers
  - `edge`: caddy (also on `internal`)
- `postgres`: `postgres:17`, volume `pg-data`, healthcheck, password `${POSTGRES_PASSWORD:?…}`.
- `hub`:
  - Hardening: `read_only: true`, `tmpfs: [/tmp]`, `cap_drop: [ALL]`, `security_opt: [no-new-privileges:true]`.
  - Env: `DATABASE_URL` built from the Postgres vars; `LLM_HUB_MASTER_KEY: ${LLM_HUB_MASTER_KEY:?…}`; admin bootstrap vars passed through; `TZ`.
  - Volume `./codex:/home/llmhub/.codex:ro`: the user copies `auth.json` there once for OpenAI OAuth, then the hub refreshes into the DB.
  - Healthcheck on `/healthz`, `depends_on` postgres healthy, `restart: unless-stopped`.
- `caddy`:
  - `command: caddy run --config /etc/caddy/Caddyfile.vps --adapter caddyfile`
  - Ports `${LLM_HUB_HTTP_PORT:-80}:80`, `${LLM_HUB_HTTPS_PORT:-443}:443`, `${LLM_HUB_HTTPS_PORT:-443}:443/udp`
  - Volumes `caddy-data`, `caddy-config`
  - Env `LLM_HUB_DOMAIN: ${LLM_HUB_DOMAIN:?…}`, `LLM_HUB_ACME_EMAIL`
- `backup`: `postgres:17` running `deploy/backup.sh` (mounted read-only) with `/backups` = volume `backups`.
  - `LLM_HUB_BACKUP_KEEP_DAYS` (default 14) and `LLM_HUB_BACKUP_EVERY_SECONDS` (default 86400).
  - Each dump: `pg_dump -Fc` → `llm-hub-<UTC stamp>.dump.partial` → rename on success → prune `*.dump` older than N days, only after a success.
- `deploy/.env.example` documents every variable.

- [ ] Step 1: `test_deploy_layout.sh`:
  - only caddy has `ports`
  - hub is `read_only` and drops all capabilities
  - no service has `build:`
  - postgres and backup are only on `internal`
  - `docker compose -f deploy/compose.yml config` with a full dummy env succeeds, and with `LLM_HUB_DOMAIN` unset it fails naming `LLM_HUB_DOMAIN` (skipped when docker is missing)
  - `backup.sh` writes `.partial` and prunes after success: run it against a fake `pg_dump` on PATH, once succeeding and once failing

  Run it: FAIL.
- [ ] Step 2: Implement it, then run `mise run test`: green.
- [ ] Step 3: Local smoke run:
  - Tag the local images as the GHCR names.
  - Run `docker compose -f deploy/compose.yml --env-file <scratch env> -p llm-hub-smoke up -d` with `LLM_HUB_DOMAIN=localhost` (Caddy's internal CA) and ports 8480/8443.
  - Check: `curl -kfsS https://localhost:8443/healthz` → `ok`; a login with the bootstrap admin → 200; `/ui/` → 200; a manual backup run produces a `.dump`.
  - Tear it down with `down -v`. Record the results in the ledger.
- [ ] Step 4: Commit `feat(deploy): add the VPS compose stack with backups`.

### Task 4: CI and multi-arch image release

**Files:** Create `.github/workflows/ci.yml` and `.github/workflows/release.yml`.

**Interfaces:**
- `ci.yml`, on pull requests and pushes to `develop`/`main`. Jobs:
  - `rust`: fmt check, clippy `-D warnings` with `--features hub/pg-tests`, `cargo test --workspace`. It has a `postgres:17` service; `cargo test -p hub --features pg-tests` runs with `DATABASE_URL` pointing at it and `SQLX_OFFLINE=false`.
  - `web`: bun install, check:api, typecheck, lint, test.
  - `shell`: `bash mise/tasks/tests/*.sh` via `mise run test`.
- `release.yml`, on tags `v*` and `workflow_dispatch`:
  - Matrix `{amd64: ubuntu-24.04, arm64: ubuntu-24.04-arm}` × image `{hub: crates/hub/Dockerfile, web: apps/web/Dockerfile}`, target `runner`.
  - Each cell pushes by digest to `ghcr.io/sofinwave/llm-hub` / `llm-hub-web` with GHA cache.
  - A merge job creates the manifest lists tagged `<version>` and `latest`. `permissions: packages: write`.

- [ ] Step 1: Run `actionlint` on both files: clean (this is the test; Actions cannot run locally).
- [ ] Step 2: Commit `ci: add checks and multi-arch image release`.

### Task 5: Deploy doc and cutover

**Files:** Create `docs/deploy-vps.md`. Modify `README.md`, `CLAUDE.md` (Running in Docker), `.env.example` (points to `deploy/.env.example`).

The doc covers:
1. Prerequisites: a VPS with Docker, ports 22/80/443 open, and a DNS A/AAAA record straight at the VPS (no Cloudflare proxy: its ~100 s origin timeout cuts long streams).
2. Installing: copy `deploy/` to the VPS, create `.env` (`openssl rand -base64 32` for the master key), then `docker compose pull && docker compose up -d`.
3. First login and creating a virtual key.
4. OpenAI OAuth: copy `~/.codex/auth.json` into `deploy/codex/` once.
5. Cutover from the local SQLite stack: take a container `.backup` of `proxy.db`, copy it and `pricing.db` to the VPS, run `docker compose run --rm -v ./import:/import:ro hub llm-hub import-sqlite --proxy-db /import/proxy.db --pricing-db /import/pricing.db` against the empty DB, point clients at `https://<domain>` with virtual keys, then stop the old stack.
6. Upgrades (`LLM_HUB_VERSION`, pull, up).
7. Backups and restore (`pg_restore`), with a reminder to copy the `backups` volume off-site.
8. Troubleshooting (certificate issuance, logs).

- [ ] Step 1: Write the doc. Check that every command in it exists (`mise run test`, `actionlint`, and the compose config from Task 3 still green).
- [ ] Step 2: Commit `docs: add the VPS deploy and cutover guide`.
