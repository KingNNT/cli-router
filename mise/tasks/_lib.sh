#!/usr/bin/env bash
# _lib.sh — sourced by service/* scripts to get OS detection + path vars.
# Test by setting UNAME_S before sourcing.

# When sourced, set -e etc. belong to the caller; this library only uses
# parameter expansion so it is safe under any shell settings.

_os_from_uname() {
    case "${UNAME_S:-$(uname -s)}" in
        Darwin) printf '%s' macos ;;
        Linux)  printf '%s' linux ;;
        *)      printf '' ;;
    esac
}

OS="$(_os_from_uname)"
if [ -z "$OS" ]; then
    printf 'error: unsupported OS %q. Supported: macOS (Darwin), Linux.\n' "${UNAME_S:-$(uname -s)}" >&2
    return 1 2>/dev/null || exit 1
fi

# Shared by both platforms
SERVICE_BIN="$HOME/.cargo/bin/cli-router-proxy"

case "$OS" in
    macos)
        SERVICE_LABEL="com.cli-router.proxy"
        SERVICE_UNIT_PATH="$HOME/Library/LaunchAgents/com.cli-router.proxy.plist"
        SERVICE_TARGET="gui/$(id -u)/$SERVICE_LABEL"
        SERVICE_LOG_OUT="$HOME/Library/Logs/cli-router-proxy.log"
        SERVICE_LOG_ERR="$HOME/Library/Logs/cli-router-proxy.err"
        ;;
    linux)
        SERVICE_LABEL="cli-router-proxy"
        SERVICE_UNIT_PATH="$HOME/.config/systemd/user/cli-router-proxy.service"
        SERVICE_TARGET=""  # not used; systemd handles by unit name
        SERVICE_LOG_OUT="" # not used; journalctl -u <unit> serves logs
        SERVICE_LOG_ERR=""
        ;;
esac

# Tell consumers where to put runtime state (logs dir, env file).
PROD_CONFIG="$HOME/.config/cli-router/config.toml"
SERVICE_ENV_FILE="$HOME/.config/cli-router/.env"

# Repo root (this file lives at <root>/mise/tasks/_lib.sh).
PROJECT_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
export PROJECT_ROOT

# Print the COMPOSE_FILE value for <dev|prod>. Prod publishes Caddy on the
# prod host port, so it maps HOST_MACHINE_PROD_CADDY_PORT onto
# HOST_MACHINE_CADDY_PORT first. A port file is included only when its
# HOST_MACHINE_<SVC>_PORT variable is set and not the literal "false", and
# only when the stack defines that service.
# True when any of the colon-separated compose files defines service <svc>.
compose_defines_service() {
    local list="$1" svc="$2" file
    local IFS=':'
    for file in $list; do
        grep -qE "^  ${svc}:" "$PROJECT_ROOT/$file" 2>/dev/null && return 0
    done
    return 1
}

compose_files() {
    local mode="${1:-}"
    if [ "$mode" = "prod" ]; then
        # The prod stack publishes only what its HOST_MACHINE_PROD_* names;
        # the dev values never leak in. Postgres stays unpublished by default.
        HOST_MACHINE_CADDY_PORT="${HOST_MACHINE_PROD_CADDY_PORT:-}"
        HOST_MACHINE_POSTGRES_PORT="${HOST_MACHINE_PROD_POSTGRES_PORT:-}"
        export HOST_MACHINE_CADDY_PORT HOST_MACHINE_POSTGRES_PORT
    fi

    local files="docker-compose.yml"
    if [ "$mode" = "dev" ]; then
        files="$files:docker-compose.override.yml"
    fi

    local f svc var val
    for f in .docker/compose/ports/*.yml; do
        [ -f "$f" ] || continue
        svc="$(basename "$f" .yml)"
        var="HOST_MACHINE_$(printf '%s' "$svc" | tr '[:lower:]' '[:upper:]')_PORT"
        eval "val=\"\${$var:-}\""
        [ -n "$val" ] && [ "$val" != "false" ] || continue
        # Only publish a port for a service this stack defines.
        if compose_defines_service "$files" "$svc"; then
            files="$files:$f"
        fi
    done
    printf '%s\n' "$files"
}

# Export HOST_UID/HOST_GID/HOME/TZ for the compose files. TZ is derived from
# the /etc/localtime symlink when unset, and fails loudly when it can't be.
export_docker_env() {
    HOST_UID="${HOST_UID:-$(id -u)}"
    HOST_GID="${HOST_GID:-$(id -g)}"
    export HOST_UID HOST_GID

    if [ -z "${TZ:-}" ]; then
        local resolved
        if ! resolved="$(readlink /etc/localtime 2>/dev/null)"; then
            printf 'error: cannot determine timezone: TZ is unset and /etc/localtime cannot be read\n' >&2
            return 1
        fi
        TZ="${resolved#*zoneinfo/}"
        if [ -z "$TZ" ] || [ "$TZ" = "$resolved" ]; then
            printf 'error: cannot determine timezone: /etc/localtime resolves to %s\n' "$resolved" >&2
            return 1
        fi
    fi
    export TZ HOME
}

# Return 0 when the LaunchAgent/systemd proxy is still loaded (i.e. the old
# non-Docker service would collide with the prod container).
service_unit_loaded() {
    case "$OS" in
        macos)
            launchctl print "$SERVICE_TARGET" >/dev/null 2>&1
            ;;
        linux)
            systemctl --user is-active "$SERVICE_LABEL" >/dev/null 2>&1
            ;;
        *)
            return 1
            ;;
    esac
}

# Return 0 when the named compose project has at least one running container.
stack_running() {
    local project="${1:-}"
    [ -n "$project" ] || return 1
    local out
    out="$(docker ps --filter "label=com.docker.compose.project=$project" --filter "status=running" -q 2>/dev/null)" || return 1
    [ -n "$out" ]
}

# Return 0 when a host port is published and currently LISTENing.
host_port_in_use() {
    local port="${1:-}"
    [ -n "$port" ] && [ "$port" != "false" ] || return 1
    lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1
}

# The hub in this checkout runs on Postgres. Until the VPS stack (phase 4)
# replaces it, refuse to rebuild or install over the running SQLite-era prod
# stack unless the prod Postgres env is complete. Prints the reason and
# returns 1; callers run it before any docker or install command.
require_prod_env() {
    local untouched="the running cli-router prod stack was left untouched"
    if [ -z "${LLM_HUB_MASTER_KEY:-}" ] || [ -z "${DATABASE_URL:-}" ]; then
        echo "error: phase-2 hub needs LLM_HUB_MASTER_KEY and DATABASE_URL; $untouched" >&2
        return 1
    fi
    if [ -z "${POSTGRES_PASSWORD:-}" ]; then
        echo "error: POSTGRES_PASSWORD is not set (the prod Postgres container needs it); $untouched" >&2
        return 1
    fi
    case "$DATABASE_URL" in
        *@postgres:* | *@postgres/*) ;;
        *)
            echo "error: DATABASE_URL must reach the compose Postgres (postgres://...@postgres:5432/...); $untouched" >&2
            return 1
            ;;
    esac
}
