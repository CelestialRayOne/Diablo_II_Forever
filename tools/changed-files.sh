#!/bin/bash
# Lists every changed file of the engine repos in CHANGED-FILES.txt.
cd "$(dirname "$0")/.." || exit 1
for r in d2-proto d2-server d2-gateway d2r-engine d2r-client casc-reader-rs; do
  echo "### $r ($(git -C engine/$r branch --show-current))"; git -C engine/$r status --short
done > CHANGED-FILES.txt
wc -l CHANGED-FILES.txt
