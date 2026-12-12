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
    assert "base compose mounts data dir" "$(grep -qF '${HOME}/.local/share/cli-router:${HOME}/.local/share/cli-router' "$COMPOSE" && echo yes || echo no)" "yes"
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
    for needle in 'flush_interval -1' 'auto_https off' 'forbidden host' 'immutable' 'reverse_proxy proxy:8787'; do
        assert "Caddyfile contains '$needle'" "$(grep -qF "$needle" "$CADDY" && echo yes || echo no)" "yes"
    done
else
    assert "Caddyfile exists" "missing" "present"
fi

# --- compose config validity (skipped without docker) --------------
if command -v docker >/dev/null 2>&1; then
    if (cd "$ROOT" && HOME="$HOME" TZ=UTC HOST_MACHINE_CADDY_PORT=8799 \
        docker compose -f docker-compose.yml -f .docker/compose/ports/caddy.yml config -q >/dev/null 2>&1); then
        assert "compose config validates" "yes" "yes"
    else
        assert "compose config validates" "no" "yes"
    fi
else
    printf '  skip - docker not found\n'
fi

printf '\n%s assertions, %s failed\n' "$TESTS" "$FAILS"
[ "$FAILS" -eq 0 ]
