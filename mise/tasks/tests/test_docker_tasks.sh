#!/usr/bin/env bash
# Tests for the mise Docker tasks and their _lib.sh helpers: compose-file
# assembly, TZ derivation, and the up/dev-init preflights. docker, launchctl,
# systemctl, readlink, lsof, cp and sqlite3 are stubbed via PATH shims that log
# their arguments, so nothing touches a real DB, Docker daemon, or launchd job.
# Run via `mise run test` (or `bash mise/tasks/tests/test_docker_tasks.sh`).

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

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
LIB="$ROOT/mise/tasks/_lib.sh"

if [ ! -f "$LIB" ]; then
    printf 'FATAL: missing %s\n' "$LIB" >&2
    exit 1
fi

# --- scratch dir + PATH shims (log every invocation) --------------
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
BIN="$TMP/bin"
mkdir -p "$BIN" "$TMP/home"
SHIM_LOG="$TMP/shims.log"
export SHIM_LOG

cat > "$BIN/docker" <<'SHIM'
#!/usr/bin/env bash
{ printf 'docker'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
case "$*" in
    *"label=com.docker.compose.project="*)
        if [ -n "${DOCKER_STACK_UP:-}" ]; then
            case "$* " in
                *"label=com.docker.compose.project=$DOCKER_STACK_UP "*) printf 'fake-container-id\n' ;;
            esac
        fi
        ;;
esac
exit 0
SHIM

cat > "$BIN/launchctl" <<'SHIM'
#!/usr/bin/env bash
{ printf 'launchctl'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
[ "${SERVICE_UNIT_STATE:-}" = "loaded" ]
SHIM

cat > "$BIN/systemctl" <<'SHIM'
#!/usr/bin/env bash
{ printf 'systemctl'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
[ "${SERVICE_UNIT_STATE:-}" = "loaded" ]
SHIM

cat > "$BIN/readlink" <<'SHIM'
#!/usr/bin/env bash
{ printf 'readlink'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
if [ -n "${TZ_READLINK_TARGET:-}" ]; then
    printf '%s\n' "$TZ_READLINK_TARGET"
else
    exit 1
fi
SHIM

cat > "$BIN/lsof" <<'SHIM'
#!/usr/bin/env bash
{ printf 'lsof'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
[ "${PORT_IN_USE:-}" = "yes" ]
SHIM

cat > "$BIN/cp" <<'SHIM'
#!/usr/bin/env bash
{ printf 'cp'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
exit 0
SHIM

cat > "$BIN/sqlite3" <<'SHIM'
#!/usr/bin/env bash
{ printf 'sqlite3'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
exit 0
SHIM

chmod +x "$BIN"/*

export PATH="$BIN:$PATH"
export UNAME_S=Darwin
# shellcheck disable=SC1090,SC1091
. "$LIB"

cd "$ROOT"

HOME="$TMP/home"
export HOME
HOST_UID=501
HOST_GID=20
export HOST_UID HOST_GID

# --- helpers ------------------------------------------------------
reset_env() {
    unset TZ TZ_READLINK_TARGET DOCKER_STACK_UP SERVICE_UNIT_STATE PORT_IN_USE \
          LLM_HUB_MASTER_KEY DATABASE_URL POSTGRES_PASSWORD \
          HOST_MACHINE_CADDY_PORT HOST_MACHINE_PROD_CADDY_PORT HOST_MACHINE_POSTGRES_PORT \
          HOST_MACHINE_PROD_POSTGRES_PORT 2>/dev/null || true
    : > "$SHIM_LOG"
    rm -rf "$HOME/.local/share/cli-router"
}

# Count log lines containing a literal substring (always exits 0).
log_count() {
    grep -cF -- "$1" "$SHIM_LOG" 2>/dev/null || true
}

# --- compose file assembly ----------------------------------------
reset_env
HOST_MACHINE_CADDY_PORT=8788
compose_files dev > "$TMP/out"
assert "compose_files dev includes base+override+caddy" \
    "$(cat "$TMP/out")" \
    "docker-compose.yml:docker-compose.override.yml:.docker/compose/ports/caddy.yml"

reset_env
HOST_MACHINE_PROD_CADDY_PORT=8787
compose_files prod > "$TMP/out"
assert "compose_files prod includes base+caddy" \
    "$(cat "$TMP/out")" \
    "docker-compose.yml:.docker/compose/ports/caddy.yml"
assert "compose_files prod maps prod port onto caddy port" \
    "${HOST_MACHINE_CADDY_PORT:-}" "8787"

reset_env
HOST_MACHINE_CADDY_PORT=
compose_files dev > "$TMP/out"
assert "compose_files omits caddy when port unset" \
    "$(cat "$TMP/out")" \
    "docker-compose.yml:docker-compose.override.yml"

reset_env
HOST_MACHINE_CADDY_PORT=false
compose_files dev > "$TMP/out"
assert "compose_files omits caddy when port false" \
    "$(cat "$TMP/out")" \
    "docker-compose.yml:docker-compose.override.yml"

reset_env
HOST_MACHINE_CADDY_PORT=8788
HOST_MACHINE_POSTGRES_PORT=5433
compose_files dev > "$TMP/out"
assert "compose_files dev includes the postgres port when set" \
    "$(cat "$TMP/out")" \
    "docker-compose.yml:docker-compose.override.yml:.docker/compose/ports/caddy.yml:.docker/compose/ports/postgres.yml"

reset_env
HOST_MACHINE_PROD_CADDY_PORT=8787
HOST_MACHINE_POSTGRES_PORT=5433
compose_files prod > "$TMP/out"
assert "compose_files prod ignores the dev postgres port (prod postgres is unpublished)" \
    "$(cat "$TMP/out")" \
    "docker-compose.yml:.docker/compose/ports/caddy.yml"

# --- TZ derivation ------------------------------------------------
reset_env
TZ=UTC
export_docker_env
assert "export_docker_env keeps preset TZ" "$TZ" "UTC"

reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
export_docker_env
assert "export_docker_env derives TZ from /etc/localtime" "$TZ" "Asia/Ho_Chi_Minh"

reset_env
err="$(mktemp)"
export_docker_env 2>"$err"
rc=$?
assert "export_docker_env fails when TZ undeterminable" "$rc" "1"
assert "tz failure mentions cannot determine timezone" \
    "$(grep -c 'cannot determine timezone' "$err")" "1"

# --- prod:docker:up refuses without the phase-2 env, before docker --
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
out=$(bash "$ROOT/mise/tasks/prod/docker/up" 2>&1)
rc=$?
assert "prod:docker:up refuses without LLM_HUB_MASTER_KEY/DATABASE_URL" "$rc" "1"
assert "prod:docker:up names both variables" \
    "$(printf '%s' "$out" | grep -cF 'error: phase-2 hub needs LLM_HUB_MASTER_KEY and DATABASE_URL; the running cli-router prod stack was left untouched')" "1"
assert "prod:docker:up calls no docker command without the env" "$(log_count 'docker')" "0"

reset_env
LLM_HUB_MASTER_KEY=k
export LLM_HUB_MASTER_KEY
out=$(bash "$ROOT/mise/tasks/prod/docker/up" 2>&1)
rc=$?
assert "prod:docker:up refuses with only the master key" "$rc" "1"
assert "prod:docker:up with only the key calls no docker" "$(log_count 'docker')" "0"

reset_env
LLM_HUB_MASTER_KEY=k
DATABASE_URL=postgres://u:p@postgres:5432/db
export LLM_HUB_MASTER_KEY DATABASE_URL
out=$(bash "$ROOT/mise/tasks/prod/docker/up" 2>&1)
rc=$?
assert "prod:docker:up refuses without POSTGRES_PASSWORD" "$rc" "1"
assert "prod:docker:up names POSTGRES_PASSWORD" "$(printf '%s' "$out" | grep -c 'POSTGRES_PASSWORD')" "1"
assert "prod:docker:up without the password calls no docker" "$(log_count 'docker')" "0"

reset_env
LLM_HUB_MASTER_KEY=k
DATABASE_URL=postgres://llm_hub:llm_hub@127.0.0.1:5433/llm_hub
POSTGRES_PASSWORD=pw
export LLM_HUB_MASTER_KEY DATABASE_URL POSTGRES_PASSWORD
out=$(bash "$ROOT/mise/tasks/prod/docker/up" 2>&1)
rc=$?
assert "prod:docker:up refuses a DATABASE_URL outside the compose network" "$rc" "1"
assert "prod:docker:up names the expected host" "$(printf '%s' "$out" | grep -c '@postgres')" "1"
assert "prod:docker:up with a host URL calls no docker" "$(log_count 'docker')" "0"

# --- prod:docker:up refuses when a service unit is loaded ---------
reset_env
LLM_HUB_MASTER_KEY=k
DATABASE_URL=postgres://u:p@postgres:5432/db
POSTGRES_PASSWORD=pw
export LLM_HUB_MASTER_KEY DATABASE_URL POSTGRES_PASSWORD
SERVICE_UNIT_STATE=loaded
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export SERVICE_UNIT_STATE TZ_READLINK_TARGET
mkdir -p "$HOME/.local/share/cli-router"
out=$(bash "$ROOT/mise/tasks/prod/docker/up" 2>&1)
rc=$?
assert "prod:docker:up refuses when service unit loaded" "$rc" "1"
assert "prod:docker:up prints uninstall command" \
    "$(printf '%s' "$out" | grep -c 'mise run prod:service:uninstall')" "1"
assert "prod:docker:up never calls compose up" "$(log_count 'compose up')" "0"

# --- local:docker:up warns when nothing is published --------------
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
# No SQLite dev DB: the dev stack runs on its own Postgres.
out=$(bash "$ROOT/mise/tasks/local/docker/up" 2>&1)
rc=$?
assert "local:docker:up starts when nothing published" "$rc" "0"
assert "local:docker:up warns not published" \
    "$(printf '%s' "$out" | grep -c 'not published')" "1"
assert "local:docker:up still calls compose up" "$(log_count 'compose up')" "1"

# --- dev:import backs up prod on the container side, imports in dev --
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
DOCKER_STACK_UP=cli-router
export DOCKER_STACK_UP
mkdir -p "$HOME/.local/share/cli-router"
: > "$HOME/.local/share/cli-router/proxy.db"
: > "$HOME/.local/share/cli-router/pricing.db"
out=$(bash "$ROOT/mise/tasks/dev/import" 2>&1)
rc=$?
assert "dev:import succeeds when prod stack up" "$rc" "0"
assert "dev:import backs up proxy.db in the prod container" \
    "$(log_count '-p cli-router exec -T proxy sqlite3')" "1"
assert "dev:import runs the importer in the dev project" \
    "$(log_count '-p cli-router-dev run --rm')" "1"
assert "dev:import passes both SQLite files" \
    "$(log_count 'import-sqlite --proxy-db /import/proxy.db --pricing-db /import/pricing.db')" "1"
assert "dev:import removes its plaintext backups" \
    "$([ -e "$HOME/.local/share/cli-router/dev/import" ] && echo present || echo gone)" "gone"

# --- dev:import without pricing.db leaves the flag out --------------
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
mkdir -p "$HOME/.local/share/cli-router"
: > "$HOME/.local/share/cli-router/proxy.db"
out=$(bash "$ROOT/mise/tasks/dev/import" 2>&1)
rc=$?
assert "dev:import succeeds without pricing.db" "$rc" "0"
assert "dev:import backs up proxy.db on the host when prod is down" "$(log_count 'sqlite3 ')" "1"
assert "dev:import omits --pricing-db" "$(log_count '--pricing-db')" "0"

# --- dev:import refuses while the dev stack is up --------------------
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
DOCKER_STACK_UP=cli-router-dev
export DOCKER_STACK_UP
mkdir -p "$HOME/.local/share/cli-router"
: > "$HOME/.local/share/cli-router/proxy.db"
out=$(bash "$ROOT/mise/tasks/dev/import" 2>&1)
rc=$?
assert "dev:import refuses when dev stack up" "$rc" "1"
assert "dev:import with the stack up imports nothing" "$(log_count 'import-sqlite')" "0"

# --- dev:import needs the prod DB ----------------------------------
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
out=$(bash "$ROOT/mise/tasks/dev/import" 2>&1)
rc=$?
assert "dev:import refuses without a prod DB" "$rc" "1"
assert "dev:import runs no importer without a prod DB" "$(log_count 'import-sqlite')" "0"

# --- dev:reset asks before removing the dev Postgres volume ---------
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
mkdir -p "$HOME/.local/share/cli-router"
: > "$HOME/.local/share/cli-router/proxy.db"
out=$(echo n | bash "$ROOT/mise/tasks/dev/reset" 2>&1)
rc=$?
assert "dev:reset without confirmation exits 1" "$rc" "1"
assert "dev:reset without confirmation removes no volume" "$(log_count 'volume rm')" "0"
assert "dev:reset without confirmation imports nothing" "$(log_count 'import-sqlite')" "0"

reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
mkdir -p "$HOME/.local/share/cli-router"
: > "$HOME/.local/share/cli-router/proxy.db"
out=$(echo y | bash "$ROOT/mise/tasks/dev/reset" 2>&1)
rc=$?
assert "dev:reset with confirmation succeeds" "$rc" "0"
assert "dev:reset removes the dev Postgres volume" \
    "$(log_count 'volume rm cli-router-dev_pg-data-dev')" "1"
assert "dev:reset re-imports" "$(log_count 'import-sqlite')" "1"

# --- dev:reset refuses while the dev stack is up --------------------
reset_env
TZ_READLINK_TARGET=/var/db/timezone/zoneinfo/Asia/Ho_Chi_Minh
export TZ_READLINK_TARGET
DOCKER_STACK_UP=cli-router-dev
export DOCKER_STACK_UP
out=$(echo y | bash "$ROOT/mise/tasks/dev/reset" 2>&1)
rc=$?
assert "dev:reset refuses when dev stack up" "$rc" "1"
assert "dev:reset with the stack up removes no volume" "$(log_count 'volume rm')" "0"

# --- prod:apps install/uninstall target the llm-hub crates ---------
cat > "$BIN/cargo-stub" <<'SHIM'
#!/usr/bin/env bash
{ printf 'cargo'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
case "$1" in uninstall) echo "error: package \`$2\` is not installed" >&2; exit 101 ;; esac
exit 0
SHIM
chmod +x "$BIN/cargo-stub"
for task in install-hub-tui install-collector uninstall-hub-tui uninstall-collector; do
    reset_env
    CARGO="$BIN/cargo-stub" bash "$ROOT/mise/tasks/prod/apps/$task" >/dev/null 2>&1
    rc=$?
    assert "prod:apps:$task exits 0" "$rc" "0"
    case "$task" in
        install-hub-tui) assert "install-hub-tui installs crates/hub-tui" "$(log_count 'cargo install --locked --force --path crates/hub-tui')" "1" ;;
        install-collector) assert "install-collector installs crates/collector" "$(log_count 'cargo install --locked --force --path crates/collector')" "1" ;;
        uninstall-hub-tui)
            assert "uninstall-hub-tui removes hub-tui" "$(log_count 'cargo uninstall hub-tui')" "1"
            assert "uninstall-hub-tui removes old proxy-tui" "$(log_count 'cargo uninstall proxy-tui')" "1" ;;
        uninstall-collector)
            assert "uninstall-collector removes collector" "$(log_count 'cargo uninstall collector')" "1"
            assert "uninstall-collector removes old analysis" "$(log_count 'cargo uninstall analysis')" "1" ;;
    esac
done

# --- prod:deploy / prod:apps:install refuse before installing anything --
cat > "$BIN/mise" <<'SHIM'
#!/usr/bin/env bash
{ printf 'mise'; printf ' %s' "$@"; printf '\n'; } >> "$SHIM_LOG"
exit 0
SHIM
chmod +x "$BIN/mise"
for task in deploy apps/install; do
    reset_env
    bash "$ROOT/mise/tasks/prod/$task" >/dev/null 2>&1
    rc=$?
    assert "prod:$task refuses without the phase-2 env" "$rc" "1"
    assert "prod:$task runs nothing without the env" "$(log_count 'mise run')" "0"
done
rm -f "$BIN/mise"

printf '\n%s assertions, %s failed\n' "$TESTS" "$FAILS"
exit "$FAILS"
