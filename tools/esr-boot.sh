#!/bin/bash
# Starts the debug server on the ESR package for N seconds (default 120); log run/esr-boot.log
cd "/e/diablo 2 forever"; T=${1:-120}
EXE=engine/target/d2-server/x86_64-pc-windows-msvc/debug/d2-server.exe
sleep "$T" | nice -n 10 "$EXE" serve-tcpip -ip 127.0.0.1:0 --exit-on-input-end --data-dir "F:/Diablo II Resurrected" --mods-dir "E:/diablo 2 forever/mods" > run/esr-boot.log 2>&1
echo "exit ${PIPESTATUS[1]}"; cut -c1-1500 run/esr-boot.log | head -60
