#!/bin/bash
# All network play tests in parts, in the queue for tests: tools/wire-suite.sh <log> <parts> [filter...]
R="/e/diablo 2 forever"; W="$R${LANE:+/lanes/$LANE}/engine/d2-server"; log="$1" parts="$2"; shift 2
case "$log" in /*|?:*) ;; *) log="E:/diablo 2 forever/$log";; esac
out=$(bash "$R/tools/cargo-low.sh" d2-server test --offline -p d2-server --test esr_package -j 6 --no-run 2>&1)
exe=$(printf '%s\n' "$out" | sed -n 's/.*Executable.*(\(.*\.exe\)).*/\1/p' | tr '\\' '/' | tail -1)
[ -n "$exe" ] || { printf '%s\n' "$out" | grep -E '^error' -A9 | head -60; exit 1; }
cd "$W" && QUEUE=tests BUILD_SLOTS=3 exec nice -n 10 python "$R/tools/build-slot.py" python "$R/tools/shard-tests.py" "$exe" "$(cygpath -m "$W")" "$log" "$parts" --ignored "$@"
