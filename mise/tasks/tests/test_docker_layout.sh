#!/usr/bin/env bash
# Tests for the Docker layout: base compose, port files, Caddyfile.
# Run via `mise run test` (or `bash mise/tasks/tests/test_docker_layout.sh`).

set -uo pipefail

TESTS=0
FAILS=0

assert() {
    local label="$1" actual="$2" expected="$3"
    TESTS=$((TESTS + 1))
    if [ "$actual" = "$expected" ]; then
        printf '  ok   - %s\n' "$label"
    else
        printf '  FAIL - %s (expected %q, got %q)\n' "$label" "$expected" "$actual"
        FAILS=$((FAILS + 1))
    fi
}

# Repo root (this file lives under mise/tasks/tests/).
ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"

# --- docker-compose.yml --------------------------------------------
COMPOSE="$ROOT/docker-compose.yml"
if [ -f "$COMPOSE" ]; then
    if grep -qF 'ports:' "$COMPOSE"; then
        assert "base compose has no ports:" "no" "yes"
    else
        assert "base compose has no ports:" "yes" "yes"
    fi
    assert "base compose sets project name" "$(grep -qF 'name: cli-router' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose binds 0.0.0.0" "$(grep -qF 'CLI_ROUTER_BIND: 0.0.0.0' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose pins port 8787" "$(grep -qF 'CLI_ROUTER_PORT: "8787"' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose sets container mode" "$(grep -qF 'CLI_ROUTER_CONTAINER: "1"' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose no longer mounts the SQLite data dir" "$(grep -qF '.local/share/cli-router' "$COMPOSE" && echo yes || echo no)" "no"
    assert "base compose passes DATABASE_URL" "$(grep -qF 'DATABASE_URL: ${DATABASE_URL:-}' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose passes LLM_HUB_MASTER_KEY" "$(grep -qF 'LLM_HUB_MASTER_KEY: ${LLM_HUB_MASTER_KEY:-}' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose passes LLM_HUB_ADMIN_USERNAME" "$(grep -qF 'LLM_HUB_ADMIN_USERNAME: ${LLM_HUB_ADMIN_USERNAME:-}' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base compose passes LLM_HUB_ADMIN_PASSWORD" "$(grep -qF 'LLM_HUB_ADMIN_PASSWORD: ${LLM_HUB_ADMIN_PASSWORD:-}' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "proxy healthcheck uses /healthz" "$(grep -qF 'http://127.0.0.1:8787/healthz' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "caddy keeps X-Forwarded-For on /auth (login rate limit per client)" "$(awk '/handle \/auth\/\* \{/{f=1} f&&/header_up -X-Forwarded-For/{bad=1} f&&/^\}/{f=0} END{print (bad?"stripped":"kept")}' "$ROOT/.docker/caddy/routes.caddy")$(grep -cF 'handle /auth/* {' "$ROOT/.docker/caddy/routes.caddy")" "kept1"
    assert "hub runner image runs as a non-root user" "$(awk '/AS runner/{f=1} f&&/^USER 10001/{print "yes"}' "$ROOT/crates/hub/Dockerfile")" "yes"
    assert "caddy routes keep flush_interval -1" "$(grep -cF 'flush_interval -1' "$ROOT/.docker/caddy/routes.caddy" 2>/dev/null)" "1"
    assert "no localhost-only /ui guard" "$(grep -rlF 'foreign_ui' "$ROOT/.docker/caddy" | wc -l | tr -d ' ')" "0"
    assert "vps site sets HSTS" "$(grep -cF 'Strict-Transport-Security' "$ROOT/.docker/caddy/Caddyfile.vps" 2>/dev/null)" "1"
    assert "both caddy sites import the shared routes" "$(grep -lF 'import routes.caddy' "$ROOT/.docker/caddy/Caddyfile" "$ROOT/.docker/caddy/Caddyfile.vps" 2>/dev/null | wc -l | tr -d ' ')" "2"
    assert "web runner ships Caddyfile.vps" "$(grep -cF '.docker/caddy/' "$ROOT/apps/web/Dockerfile")" "1"
    assert "no healthcheck uses /admin/status" "$(cat "$COMPOSE" "$ROOT/docker-compose.override.yml" | grep -cF '/admin/status')" "0"
    assert "base compose has a postgres:17 service" "$(grep -qF 'image: postgres:17' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "base postgres keeps data in a named volume" "$(grep -qF 'pg-data:/var/lib/postgresql/data' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "hub waits for a healthy postgres" "$(awk '/^  proxy:/{p=1} /^  caddy:/{p=0} p' "$COMPOSE" | grep -A1 -F 'postgres:' | grep -qF 'condition: service_healthy' && echo yes || echo no)" "yes"
    assert "base compose builds crates/hub/Dockerfile" "$(grep -qF 'dockerfile: crates/hub/Dockerfile' "$COMPOSE" && echo yes || echo no)" "yes"
    DOCKERFILE="$ROOT/crates/hub/Dockerfile"
    assert "hub Dockerfile exists" "$([ -f "$DOCKERFILE" ] && echo yes || echo no)" "yes"
    assert "Dockerfile builds -p hub" "$(grep -qF 'cargo build --release -p hub' "$DOCKERFILE" && echo yes || echo no)" "yes"
    assert "Dockerfile dev runs -p hub" "$(grep -qF 'run -p hub' "$DOCKERFILE" && echo yes || echo no)" "yes"
    assert "Dockerfile builder copies the sqlx offline cache" "$(grep -qF 'COPY .sqlx/ .sqlx/' "$DOCKERFILE" && echo yes || echo no)" "yes"
    assert "Dockerfile builder builds sqlx macros offline" "$(grep -qF 'ENV SQLX_OFFLINE=true' "$DOCKERFILE" && echo yes || echo no)" "yes"
    assert "Dockerfile passes no --db flag" "$(grep -qF -- '--db' "$DOCKERFILE" && echo yes || echo no)" "no"
    assert "Dockerfile runs llm-hub" "$(grep -qF 'CMD ["llm-hub"]' "$DOCKERFILE" && echo yes || echo no)" "yes"
    assert "base compose default log filter targets the hub crate" "$(grep -qF 'RUST_LOG: ${RUST_LOG:-info,hub=debug}' "$COMPOSE" && echo yes || echo no)" "yes"
    assert "hub binary default log filter targets the hub crate" "$(grep -qF 'EnvFilter::new("info,hub=debug")' "$ROOT/crates/hub/src/main.rs" && echo yes || echo no)" "yes"
    assert "base compose mounts codex dir" "$(grep -qF '${HOME}/.codex:${HOME}/.codex' "$COMPOSE" && echo yes || echo no)" "yes"
else
    assert "base compose exists" "missing" "present"
fi

# --- .docker/compose/ports/*.yml -----------------------------------
PORT_DIR="$ROOT/.docker/compose/ports"
if [ -d "$PORT_DIR" ]; then
    found_port_file=0
    bad=0
    for f in "$PORT_DIR"/*.yml; do
        [ -f "$f" ] || continue
        found_port_file=$((found_port_file + 1))
        while IFS= read -r line; do
            if ! printf '%s\n' "$line" | grep -qE '^[[:space:]]*-[[:space:]]*"127\.0\.0\.1:\$\{HOST_MACHINE_[A-Z_]*_PORT\}:[0-9]+"[[:space:]]*$'; then
                printf '  FAIL - port entry not loopback-only: %s\n' "$line"
                bad=$((bad + 1))
            fi
        done < <(grep -E '^[[:space:]]*-' "$f")
    done
    assert "found port files" "$([ "$found_port_file" -gt 0 ] && echo yes || echo no)" "yes"
    assert "every port entry publishes loopback-only" "$([ "$bad" -eq 0 ] && echo yes || echo no)" "yes"
else
    assert "ports dir exists" "missing" "present"
fi

# --- .docker/caddy/Caddyfile ---------------------------------------
CADDY="$ROOT/.docker/caddy/Caddyfile"
if [ -f "$CADDY" ]; then
    for needle in 'flush_interval -1' 'auto_https off' 'immutable' 'reverse_proxy proxy:8787'; do
        assert "caddy config contains '$needle'" "$(grep -rqF "$needle" "$ROOT/.docker/caddy" && echo yes || echo no)" "yes"
    done
else
    assert "Caddyfile exists" "missing" "present"
fi

# --- docker-compose.override.yml -----------------------------------
OVERRIDE="$ROOT/docker-compose.override.yml"
if [ -f "$OVERRIDE" ]; then
    if grep -qF 'ports:' "$OVERRIDE"; then
        assert "override has no ports:" "no" "yes"
    else
        assert "override has no ports:" "yes" "yes"
    fi
    assert "override sets project name cli-router-dev" "$(grep -qF 'name: cli-router-dev' "$OVERRIDE" && echo yes || echo no)" "yes"
    assert "override sets UI_MODE vite" "$(grep -qF 'UI_MODE: vite' "$OVERRIDE" && echo yes || echo no)" "yes"
    target_dev_count=$(grep -cF 'target: dev' "$OVERRIDE")
    assert "override sets target dev for proxy and web" "$([ "$target_dev_count" -ge 2 ] && echo yes || echo no)" "yes"
    assert "override points the hub at the dev postgres" "$(grep -qF 'DATABASE_URL: postgres://llm_hub:llm_hub@postgres:5432/llm_hub' "$OVERRIDE" && echo yes || echo no)" "yes"
    user_count=$(grep -cF 'user: "${HOST_UID:-1000}:${HOST_GID:-1000}"' "$OVERRIDE")
    assert "override sets user for proxy and web" "$([ "$user_count" -ge 2 ] && echo yes || echo no)" "yes"
    assert "override has cargo registry named volume" "$(grep -qF 'cargo-registry:' "$OVERRIDE" && echo yes || echo no)" "yes"
    assert "override has cargo target named volume" "$(grep -qF 'cargo-target:' "$OVERRIDE" && echo yes || echo no)" "yes"
    assert "override has a dev postgres on postgres:17" "$(grep -qF 'image: postgres:17' "$OVERRIDE" && echo yes || echo no)" "yes"
    assert "dev postgres has a pg_isready healthcheck" "$(grep -qF 'pg_isready' "$OVERRIDE" && echo yes || echo no)" "yes"
    assert "dev postgres keeps data in a named volume" "$(grep -qF 'pg-data-dev:' "$OVERRIDE" && echo yes || echo no)" "yes"
    PGPORTS="$ROOT/.docker/compose/ports/postgres.yml"
    assert "postgres port file binds 127.0.0.1" "$(grep -qF '127.0.0.1:${HOST_MACHINE_POSTGRES_PORT}:5432' "$PGPORTS" 2>/dev/null && echo yes || echo no)" "yes"
    assert "override masks web node_modules" "$(grep -qF '/app/apps/web/node_modules' "$OVERRIDE" && echo yes || echo no)" "yes"
else
    assert "override exists" "missing" "present"
fi

# --- compose config validity (skipped without docker) --------------
if command -v docker >/dev/null 2>&1; then
    if (cd "$ROOT" && HOME="$HOME" TZ=UTC HOST_MACHINE_CADDY_PORT=8799 \
        docker compose -f docker-compose.yml -f .docker/compose/ports/caddy.yml config -q >/dev/null 2>&1); then
        assert "compose config validates" "yes" "yes"
    else
        assert "compose config validates" "no" "yes"
    fi
    if (cd "$ROOT" && HOME="$HOME" TZ=UTC HOST_MACHINE_CADDY_PORT=8799 HOST_UID=501 HOST_GID=20 \
        docker compose -f docker-compose.yml -f docker-compose.override.yml -f .docker/compose/ports/caddy.yml config -q >/dev/null 2>&1); then
        assert "dev compose config validates" "yes" "yes"
    else
        assert "dev compose config validates" "no" "yes"
    fi
else
    printf '  skip - docker not found\n'
fi

printf '\n%s assertions, %s failed\n' "$TESTS" "$FAILS"
[ "$FAILS" -eq 0 ]
