"""Copies ESR's interface files (panel layouts, item, panel and skill pictures) from the live install into mods/esr.
Run it again after an ESR update; only new or changed files are copied. The install is only read.
usage: esr-sync-ui.py [--check]"""
import shutil,sys
from pathlib import Path
SRC=Path("F:/Diablo II Resurrected/Eastern_Sun/Eastern_Sun.mpq/data"); DST=Path("E:/diablo 2 forever/mods/esr/data")
FOLDERS=["global/ui","hd/global/ui/items","hd/global/ui/panel","hd/global/ui/spells","hd/global/ui/hireables","hd/items"]
new=size=0
for folder in FOLDERS:
    for f in (SRC/folder).rglob("*"):
        if not f.is_file(): continue
        to=DST/f.relative_to(SRC); s=f.stat()
        if to.exists() and (to.stat().st_size,int(to.stat().st_mtime))==(s.st_size,int(s.st_mtime)): continue
        new+=1; size+=s.st_size
        if "--check" not in sys.argv: to.parent.mkdir(parents=True,exist_ok=True); shutil.copy2(f,to)
for name in ["items.json","uniques.json","sets.json"]:
    if (SRC/"hd/items"/name).exists() and not (DST/"hd/items"/name).exists() and "--check" not in sys.argv: print("missing",name)
print(f"{new} files, {size/1e6:.0f} MB","would be copied" if "--check" in sys.argv else "copied")
