#!/bin/bash
cd "/e/diablo 2 forever"; W="${LANE:+lanes/$LANE/}"; S="${LANE:+-$LANE}"; O=run/suites-client$S.txt; : > $O
export D2R_GAME="F:/Diablo II Resurrected" D2R_GAME_FILES="E:/diablo 2 forever/run/d2r-cache"
D=${W}engine/target/d2r-client/x86_64-pc-windows-msvc/debug/deps
bash tools/cargo-low.sh d2r-client test --no-run --offline --features world --lib --bin d2r-client -j 14 > run/client-build$S.txt 2>&1
grep -E "^error" -A6 run/client-build$S.txt >> $O
sed -n 's/.*Executable.*(\(.*\.exe\)).*/\1/p' run/client-build$S.txt | tr '\\' '/' | while read -r e; do e=$D/$(basename "$e"); QUEUE=tests BUILD_SLOTS=3 python tools/build-slot.py python tools/shard-tests.py "$e" ${W}engine/d2r-client "run/t$S-$(basename "$e" .exe).txt" 5 >> $O 2>&1; done
echo done >> $O
