#!/bin/bash
# Merge the branches of lanes into github-repo and copy the result back to engine/: tools/merge-lane.sh <lane…>
cd "/e/diablo 2 forever" || exit 1
python tools/publish.py || exit 1
cd github-repo; git add -A; git diff --cached --quiet || git commit -qm "${MSG:-Fixes on top of the merged work}

Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>"
before=$(git rev-parse HEAD)
for lane in "$@"; do git merge --no-edit -q "lane-$lane" || { echo "conflicts in $lane"; git diff --name-only --diff-filter=U; exit 1; }; done
bash ../tools/merge-back.sh "$before"
