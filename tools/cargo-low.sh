#!/bin/bash
# Low-priority cargo for one engine repo: tools/cargo-low.sh <repo> <cargo args...>
# With LANE=<name> it works on the source and the build folder of lanes/<name>. At most four builds run at once.
# The shader translator is built once, in the main folder, for tests everywhere.
export D2R_TRANSLATOR="${D2R_TRANSLATOR:-E:/diablo 2 forever/engine/target/dxbc-shader-translator/x86_64-pc-windows-msvc/release/dxbc-shader-translator.exe}"
R="E:/diablo 2 forever"; W="$R${LANE:+/lanes/$LANE}"
export RUSTUP_HOME="$R/tools/rustup" CARGO_HOME="$R/tools/cargo" CARGO_TARGET_DIR="$W/engine/target/$1" CARGO_BUILD_JOBS=4 CARGO_TERM_COLOR=never CARGO_INCREMENTAL=0
[ -n "$LANE" ] && export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
cd "$W/engine/$1" || exit 1
shift
free=$(df -BG --output=avail /e | tail -1 | tr -dc 0-9)
[ "$free" -lt 8 ] && echo "warning: only ${free} GB free on E:; old files in engine/target can be rebuilt" >&2
exec nice -n 10 python "$R/tools/build-slot.py" "$R/tools/cargo/bin/cargo.exe" "$@"
