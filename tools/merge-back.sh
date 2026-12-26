#!/bin/bash
# Copy what changed in github-repo since commit $1 back to engine/ and tools/.
cd "/e/diablo 2 forever/github-repo" || exit 1
git diff --name-status --no-renames "$1" HEAD -- engine tools | while IFS=$'\t' read -r how file; do
  if [ "$how" = D ]; then rm -f "../$file"; else mkdir -p "../$(dirname "$file")"; cp "$file" "../$file"; fi; echo "$how $file"
done | wc -l
