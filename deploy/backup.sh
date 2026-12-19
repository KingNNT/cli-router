#!/usr/bin/env bash
# Dumps the llm-hub database into BACKUP_DIR every LLM_HUB_BACKUP_EVERY_SECONDS
# and keeps LLM_HUB_BACKUP_KEEP_DAYS days of dumps. A dump is written to a
# .partial file and renamed only when pg_dump succeeds; old dumps are pruned
# only after a good one. `--once` takes one dump and exits (tests, manual runs).
# Connection settings come from the standard PG* variables.

set -euo pipefail

BACKUP_DIR="${BACKUP_DIR:-/backups}"
KEEP_DAYS="${LLM_HUB_BACKUP_KEEP_DAYS:-14}"
EVERY="${LLM_HUB_BACKUP_EVERY_SECONDS:-86400}"

dump_once() {
    local stamp target
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    target="$BACKUP_DIR/llm-hub-$stamp.dump"
    if ! pg_dump -Fc > "$target.partial"; then
        rm -f -- "$target.partial"
        echo "backup: pg_dump failed; kept existing dumps" >&2
        return 1
    fi
    # Explicit: errexit is off inside `dump_once || true`, so a failed rename
    # must not fall through to the pruning below.
    if ! mv -- "$target.partial" "$target"; then
        echo "backup: could not rename the dump; kept existing dumps" >&2
        return 1
    fi
    find "$BACKUP_DIR" -maxdepth 1 -name 'llm-hub-*.dump' -mtime +"$KEEP_DAYS" -delete
    # Leftovers of a dump killed mid-write (container stopped, OOM).
    find "$BACKUP_DIR" -maxdepth 1 -name 'llm-hub-*.dump.partial' -mtime +0 -delete
    echo "backup: wrote $target"
}

# Healthy when the newest dump is younger than two intervals: a backup that
# keeps failing turns the container unhealthy in `docker compose ps`.
check_recent() {
    local max_minutes=$(( EVERY * 2 / 60 + 1 ))
    [ -n "$(find "$BACKUP_DIR" -maxdepth 1 -name 'llm-hub-*.dump' -mmin -"$max_minutes" 2>/dev/null | head -n 1)" ]
}

case "${1:-}" in
    --check)
        check_recent
        exit
        ;;
    --once)
        mkdir -p "$BACKUP_DIR"
        dump_once
        exit
        ;;
    "") ;;
    *)
        echo "usage: backup.sh [--once | --check]" >&2
        exit 2
        ;;
esac

mkdir -p "$BACKUP_DIR"
while true; do
    dump_once || true
    sleep "$EVERY"
done
