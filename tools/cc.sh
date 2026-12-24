#!/bin/bash
# client check: errors with source context
cd "/e/diablo 2 forever/engine/d2r-client"
L="/e/diablo 2 forever/run/client-check.log"
"/e/diablo 2 forever/tools/cargo-low.sh" d2r-client check --features world --lib --bins --tests --message-format short > "$L" 2>&1
python "/e/diablo 2 forever/tools/errctx.py" "$L" ${1:-1}; tail -2 "$L"
