#!/bin/bash
# Plays every ESR class over the wire against the real server; log run/esr-play.log
cd "/e/diablo 2 forever"
export D2_SERVER_TEST_DATA_D2R="F:/Diablo II Resurrected" D2_SERVER_ESR_MODS_DIR="E:/diablo 2 forever/mods" RUST_BACKTRACE=0
tools/cargo-low.sh d2-server test --test esr_package -- --ignored --nocapture > run/esr-play.log 2>&1
grep -vE "^ +(Compiling|Running|Finished)|^warning" run/esr-play.log | cut -c1-900 | tail -${1:-70}
