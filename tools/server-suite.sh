#!/bin/bash
# Build the server game tests and run exactly the executable cargo reports. usage: server-suite.sh <log> <parts> [filter...]
root="E:/diablo 2 forever"; work="$root${LANE:+/lanes/$LANE}"; log="$1"; parts="$2"; shift 2; case "$log" in /*|?:*) ;; *) log="$root/$log";; esac
cd "$work/engine/d2-server" || exit 1
out=$(bash "$root/tools/cargo-low.sh" d2-server test -p d2-server-game --lib --no-run -j 14 2>&1)
exe=$(printf '%s\n' "$out" | sed -n 's/.*Executable.*(\(.*\.exe\)).*/\1/p' | tr '\\' '/' | tail -1)
[ -n "$exe" ] || { printf '%s\n' "$out" | grep -E '^error' -A9 | head -60; exit 1; }
QUEUE=tests BUILD_SLOTS=3 python "$root/tools/build-slot.py" python "$root/tools/shard-tests.py" "$exe" "$work/engine/d2-server/crates/d2-server-game" "$log" "$parts" "$@"
