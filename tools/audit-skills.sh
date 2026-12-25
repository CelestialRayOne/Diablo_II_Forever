#!/bin/bash
# Runs ESR's data audits on the built server tests: audit-skills.sh [test filters...]  (output run/skill-audit.txt)
R="E:/diablo 2 forever"
out=$(bash "$R/tools/cargo-low.sh" d2-server test -p d2-server-game --lib --no-run -j 14 2>&1)
exe=$(printf '%s\n' "$out" | sed -n 's/.*Executable.*(\(.*\.exe\)).*/\1/p' | tr '\\' '/' | tail -1)
[ -n "$exe" ] || { printf '%s\n' "$out" | grep -E '^error' -A12 | head -70; exit 1; }
cd "$R/engine/d2-server/crates/d2-server-game" || exit 1
export D2_SERVER_TEST_DATA_D2R="F:/Diablo II Resurrected" D2_SERVER_ESR_MODS_DIR="$R/mods" ESR_SKILL_AUDIT=1
[ $# -eq 0 ] && set -- esr_data
"$exe" --ignored --nocapture --test-threads=1 "$@" > "$R/run/skill-audit.txt" 2>&1
grep -a "MISSING\|PANICS\|IDLE\|^test result\|FAILED\|panicked" "$R/run/skill-audit.txt" | cut -c1-240
