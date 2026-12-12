#!/usr/bin/env bash
# Every prod script that installs the proxy crate must build the embedded web
# UI first, or the binary ships with the "UI not built" placeholder.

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

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

# Match the proxy crate exactly, not proxy-tui.
INSTALL_RE='--path crates/proxy([^-[:alnum:]_]|$)'

found=0
while IFS= read -r f; do
    found=$((found + 1))
    rel="${f#"$ROOT"/}"
    install_line=$(grep -nE -- "$INSTALL_RE" "$f" | head -1 | cut -d: -f1)
    build_line=$(grep -nE '^[[:space:]]*mise run web:build([[:space:]]|$)' "$f" | head -1 | cut -d: -f1)
    if [ -z "$build_line" ]; then
        assert "$rel runs web:build" "missing" "present"
    elif [ "$build_line" -lt "$install_line" ]; then
        assert "$rel runs web:build before cargo install" "before" "before"
    else
        assert "$rel runs web:build before cargo install" "after" "before"
    fi
done < <(grep -rlE -- "$INSTALL_RE" "$ROOT/prod")

assert "found proxy install scripts" "$([ "$found" -gt 0 ] && echo yes || echo no)" "yes"

for t in web/build dev/web; do
    assert "task $t exists" "$([ -f "$ROOT/$t" ] && echo yes || echo no)" "yes"
done

printf '\n%d tests, %d failures\n' "$TESTS" "$FAILS"
[ "$FAILS" -eq 0 ]
