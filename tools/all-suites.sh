#!/bin/bash
# Compile check, then every normal test, as far as possible at the same time: tools/all-suites.sh <name of the round>
unset LANE; R="/e/diablo 2 forever"; cd "$R" || exit 1; o="run/m/$1"; mkdir -p "$o"
bash tools/cargo-low.sh d2-server check --offline --workspace --tests -j 5 > "$o/check-server.txt" 2>&1 & a=$!
bash tools/cargo-low.sh d2r-client check --offline --features world --tests -j 5 > "$o/check-client.txt" 2>&1 & b=$!
bash tools/cargo-low.sh d2r-engine check --offline -p d2r-ui -p d2r-render-skills -p d2r-render --features d2r-render-skills/map-viewer,d2r-render/map-viewer --tests -j 5 > "$o/check-engine.txt" 2>&1 & c=$!
wait $a; ea=$?; wait $b; eb=$?; wait $c; ec=$?
if [ $ea != 0 ] || [ $eb != 0 ] || [ $ec != 0 ]; then echo "does not compile"; grep -hE "^error" -A6 "$o"/check-*.txt | head -40; exit 1; fi
(bash tools/server-suite.sh "$o/server.log" 3 > "$o/server.txt" 2>&1; bash tools/esr-data-test.sh > "$o/tables.txt" 2>&1) &
(bash tools/client-suites.sh > /dev/null 2>&1; cp run/suites-client.txt "$o/client.txt") &
bash tools/engine-suites.sh "$o/engine.log" > /dev/null 2>&1 &
bash tools/cargo-low.sh d2-proto test --offline -p d2-tables -p d2-gs -p d2-save -p d2-items --lib -j 5 > "$o/data.txt" 2>&1 &
bash tools/wire-suite.sh "$o/wire.log" 2 > "$o/wire.txt" 2>&1 &
wait
missing=0
for f in server.txt tables.txt client.txt engine.log data.txt wire.txt; do echo "-- $f"; grep -qE "test result|listed;" "$o/$f" || { echo "NO RESULT"; missing=1; }; grep -hE "FAILED|test result|^error|listed;" "$o/$f" | cut -c1-200; done
[ $missing = 0 ] || echo "The round is not complete: see NO RESULT above."
