#!/bin/bash
# Run the server's tests on ESR's real tables: tools/esr-data-test.sh [name filter]
cd "$(dirname "$0")/.."
export D2_SERVER_TEST_DATA_D2R="F:/Diablo II Resurrected" D2_SERVER_ESR_MODS_DIR="E:/diablo 2 forever/mods"
bash tools/test-exe.sh d2-server crates/d2-server-game "-p d2-server-game --lib -j 14" "${1:-esr_data}" --ignored 2>&1 | grep -E "^error|^test |test result|panicked" -A5
