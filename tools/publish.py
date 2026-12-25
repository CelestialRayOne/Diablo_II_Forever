"""Copies the engine source and tools into github-repo, and lists what changed. Commits nothing."""
import os, pathlib, shutil, subprocess, sys
ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "github-repo"
REPOS = ["casc-reader-rs", "d2-gateway", "d2-proto", "d2-server", "d2r-client", "d2r-engine", "dxbc-shader-translator"]

def git(where, *args):
    return subprocess.run(["git", "-C", str(where), *args], capture_output=True, check=True).stdout

def copy(src, dst):
    now, then = src.stat(), dst.stat() if dst.exists() else None
    if then and (then.st_size, then.st_mtime_ns) == (now.st_size, now.st_mtime_ns):
        return
    if then and then.st_size == now.st_size and dst.read_bytes() == src.read_bytes():
        os.utime(dst, ns=(now.st_atime_ns, now.st_mtime_ns))
        return
    dst.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(src, dst)

for repo in REPOS:
    src, dst = ROOT / "engine" / repo, OUT / "engine" / repo
    names = {n for n in git(src, "ls-files", "-z", "--cached", "--others", "--exclude-standard").decode().split("\0") if n and (src / n).is_file()}
    for name in names:
        copy(src / name, dst / name)
    published = git(OUT, "ls-files", "-z", "--", f"engine/{repo}").decode().split("\0")
    for name in filter(None, published):
        rel = name[len(f"engine/{repo}/"):]
        if rel not in names and (OUT / name).is_file():
            print("gone from the source:", name)
            if "--delete" in sys.argv:
                (OUT / name).unlink()
for f in (ROOT / "tools").iterdir():
    if f.is_file():
        copy(f, OUT / "tools" / f.name)
