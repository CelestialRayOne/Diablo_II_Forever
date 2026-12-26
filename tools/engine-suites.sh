#!/bin/bash
# Interface and skill drawing tests of the engine: tools/engine-suites.sh <log>
R="/e/diablo 2 forever"; log="$1"; case "$log" in /*|?:*) ;; *) log="$R/$log";; esac; : > "$log"
export D2R_GAME="F:/Diablo II Resurrected" D2R_GAME_FILES="E:/diablo 2 forever/run/d2r-cache"
bash "$R/tools/cargo-low.sh" d2r-engine test --offline -p d2r-ui --lib -j 5 >> "$log" 2>&1
bash "$R/tools/cargo-low.sh" d2r-engine test --offline -p d2r-render-skills --features map-viewer --lib -j 5 >> "$log" 2>&1
bash "$R/tools/cargo-low.sh" d2r-engine test --offline -p d2r-render --features map-viewer --lib -j 5 >> "$log" 2>&1
grep -E "FAILED|test result|^error" "$log" | cut -c1-200
