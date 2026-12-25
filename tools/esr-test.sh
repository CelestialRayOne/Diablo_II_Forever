#!/bin/bash
# One ESR play test by name, with everything it prints: tools/esr-test.sh <name>
cd "/e/diablo 2 forever"
export D2_SERVER_TEST_DATA_D2R="F:/Diablo II Resurrected" D2_SERVER_ESR_MODS_DIR="E:/diablo 2 forever/mods"
bash tools/cargo-low.sh d2-server test --offline -p d2-server --test esr_package -j 6 -- "$1" --ignored --nocapture 2>&1
