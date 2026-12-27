#!/bin/bash
# Interface and drawing tests of the engine, built together and run at the same time: tools/engine-suites.sh <log>
R="/e/diablo 2 forever"; W="$R${LANE:+/lanes/$LANE}/engine/d2r-engine"; log="$1"; case "$log" in /*|?:*) ;; *) log="$R/$log";; esac
export D2R_GAME="F:/Diablo II Resurrected" D2R_GAME_FILES="E:/diablo 2 forever/run/d2r-cache"
bash "$R/tools/cargo-low.sh" d2r-engine test --offline -p d2r-ui -p d2r-render-skills -p d2r-render --features d2r-render-skills/map-viewer,d2r-render/map-viewer --lib --no-run -j 5 > "$log" 2>&1 || { grep -E "^error" -A9 "$log" | head -40; exit 1; }
export QUEUE=tests BUILD_SLOTS=3
for crate in d2r-ui d2r-render-skills d2r-render; do
  exe=$(sed -n "s/.*Executable.*(\(.*\.exe\)).*/\1/p" "$log" | tr '\\' '/' | grep -E "/${crate//-/_}-[0-9a-f]+\.exe$" | tail -1)
  if [ -z "$exe" ]; then echo "error: no test program for $crate" > "$log.$crate"; continue; fi
  (cd "$W/crates/$crate" && nice -n 10 python "$R/tools/build-slot.py" "$exe" > "$log.$crate" 2>&1; echo "exit code of $crate: $?" >> "$log.$crate") &
done
wait
for crate in d2r-ui d2r-render-skills d2r-render; do echo "== $crate"; cat "$log.$crate"; rm -f "$log.$crate"; done >> "$log"
grep -E "^== |FAILED|test result|^error|exit code of" "$log" | cut -c1-200
