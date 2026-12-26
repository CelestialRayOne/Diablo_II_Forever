"""Delete outdated build output: every compiled file of which a newer version exists and that nobody touched for some hours.
Cargo rebuilds what it misses. Do not run it while that folder builds. usage: prune-target.py <engine/target folder> [hours]"""
import collections, os, pathlib, re, sys, time
root = pathlib.Path(sys.argv[1]).resolve(); hours = float(sys.argv[2]) if len(sys.argv) > 2 else 18
if root.name != "target" or root.parent.name != "engine": sys.exit("only an engine/target folder")
found = collections.defaultdict(lambda: collections.defaultdict(list))
for folder, _, files in os.walk(root):
    if os.path.basename(folder) != "deps": continue
    for name in files:
        if m := re.match(r"(.+?)-([0-9a-f]{16})(\..*)?$", name):
            found[folder, m[1].removeprefix("lib")][m[2]].append(os.path.join(folder, name))
freed = 0
for versions in found.values():
    age = {v: max(os.stat(f).st_mtime for f in files) for v, files in versions.items()}
    for v, files in versions.items():
        if age[v] < max(age.values()) and time.time() - age[v] > hours * 3600:
            for f in files:
                size = os.stat(f).st_size
                try: os.remove(f); freed += size
                except OSError: pass  # still running
print(f"{freed / 2**30:.1f} GB freed")
