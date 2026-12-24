#!/bin/bash
# Low-priority cargo for one engine repo: tools/cargo-low.sh <repo> <cargo args...>  (one job at a time, 2 compile threads)
R="E:/diablo 2 forever"
export RUSTUP_HOME="$R/tools/rustup" CARGO_HOME="$R/tools/cargo" CARGO_TARGET_DIR="$R/engine/target/$1" CARGO_BUILD_JOBS=2 CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
cd "$R/engine/$1" || exit 1
shift
free=$(df -BG --output=avail /e | tail -1 | tr -dc 0-9)
[ "$free" -lt 8 ] && echo "warning: only ${free} GB free on E:; old files in engine/target can be rebuilt" >&2
exec nice -n 10 "$R/tools/cargo/bin/cargo.exe" "$@"
