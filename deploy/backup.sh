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
    mv -- "$target.partial" "$target"
    find "$BACKUP_DIR" -maxdepth 1 -name 'llm-hub-*.dump' -mtime +"$KEEP_DAYS" -delete
    echo "backup: wrote $target"
}

mkdir -p "$BACKUP_DIR"
if [ "${1:-}" = "--once" ]; then
    dump_once
    exit
fi
while true; do
    dump_once || true
    sleep "$EVERY"
done
