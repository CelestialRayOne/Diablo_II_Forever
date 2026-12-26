#!/bin/bash
# Build one test program in the build queue, then run it in the queue for tests: a test that takes minutes needs little
# CPU and must not hold a build slot. tools/test-exe.sh <repo> <folder it runs in> "<cargo arguments>" <test arguments...>
R="/e/diablo 2 forever"; W="$R${LANE:+/lanes/$LANE}/engine/$1"; repo="$1" folder="$2" build="$3"; shift 3
out=$(bash "$R/tools/cargo-low.sh" "$repo" test --offline $build --no-run 2>&1); code=$?
exe=$(printf '%s\n' "$out" | sed -n 's/.*Executable.*(\(.*\.exe\)).*/\1/p' | tr '\\' '/' | tail -1)
[ $code = 0 ] && [ -n "$exe" ] || { printf '%s\n' "$out"; exit 1; }
cd "$W/$folder" || exit 1
export QUEUE=tests BUILD_SLOTS=3
exec nice -n 10 python "$R/tools/build-slot.py" "$exe" "$@"
