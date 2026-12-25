"""Copies ESR's art, sounds, strings and panel layouts from the live mod into mods/esr, and drops what the mod no longer has.
Run it again after an ESR update; only new or changed files are copied. The install is only read. The rule tables
(global/excel) are not touched here.
usage: esr-sync-ui.py [--check]"""
import shutil,sys
from pathlib import Path
SRC=Path("F:/Diablo II Resurrected/mods/Eastern_Sun_Resurrected/Eastern_Sun_Resurrected.mpq/data"); DST=Path("E:/diablo 2 forever/mods/esr/data")
SKIP=("global/excel/","global/dataversionbuild.txt")  # the second names the game version, which is checked against the install
check="--check" in sys.argv
def files(root): return {f.relative_to(root).as_posix().lower():f for f in root.rglob("*") if f.is_file()}
src,dst=files(SRC),files(DST); new=size=gone=0
if len(src)<1000: sys.exit("the live mod was not found")
for name,f in src.items():
    if name.startswith(SKIP): continue
    s=f.stat(); to=dst.get(name) or DST/f.relative_to(SRC)
    if to.exists() and (to.stat().st_size,int(to.stat().st_mtime))==(s.st_size,int(s.st_mtime)): continue
    new+=1; size+=s.st_size
    if not check: to.parent.mkdir(parents=True,exist_ok=True); shutil.copy2(f,to)
for name,f in dst.items():
    if name.startswith(SKIP) or name in src: continue
    gone+=1
    if not check: f.unlink()
print(f"{new} files, {size/1e6:.0f} MB",*(["would be copied,",gone,"removed"] if check else ["copied,",gone,"removed"]))
