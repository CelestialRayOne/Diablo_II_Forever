"""Mark ESR quivers and throwing weapons as unlimited (stackable 2). Rerun after copying the tables again.

usage: python tools/esr-unlimited-ammo.py [--check]

The cell means "never spent, no quantity shown" to our server and client. Thrown potions keep their
quantity. The other bytes of each file stay as they are."""
import sys
from pathlib import Path

EXCEL = Path(__file__).resolve().parent.parent / "mods/esr/data/global/excel"
POTION = "tpot"

def rows(path):
    lines = path.read_bytes().split(b"\n")
    head = [c.strip().lower() for c in lines[0].decode("latin-1").rstrip("\r").split("\t")]
    return lines, head

def unlimited_types(folder):
    lines, head = rows(folder / "itemtypes.txt")
    out = set()
    for line in lines[1:]:
        cells = line.decode("latin-1").rstrip("\r").split("\t")
        if len(cells) < len(head) - 1:
            continue
        cell = lambda name: cells[head.index(name)].strip()
        if cell("code") and cell("code") != POTION and (cell("throwable") == "1" or cell("quiver")):
            out.add(cell("code"))
    return out

def patch(folder, check):
    types, missing = unlimited_types(folder), 0
    for name in ("weapons.txt", "misc.txt"):
        path = folder / name
        lines, head = rows(path)
        kind, stack, code = head.index("type"), head.index("stackable"), head.index("code")
        marked = changed = 0
        for i, line in enumerate(lines[1:], 1):
            cells = line.split(b"\t")
            if len(cells) <= max(kind, stack) or cells[kind].decode("latin-1").strip() not in types:
                continue
            if cells[stack] not in (b"1", b"2"):
                sys.exit(f"{path}: {cells[code]!r} has stackable {cells[stack]!r}, expected 1 or 2")
            marked += 1
            if cells[stack] == b"1":
                cells[stack] = b"2"
                lines[i] = b"\t".join(cells)
                changed += 1
        if changed and not check:
            path.write_bytes(b"\n".join(lines))
        missing += changed
        print(f"{path.relative_to(EXCEL)}: {marked} unlimited, {changed} {'to change' if check else 'changed'}")
    return missing

if __name__ == "__main__":
    check = "--check" in sys.argv
    left = sum(patch(folder, check) for folder in (EXCEL, EXCEL / "base"))
    sys.exit(1 if check and left else 0)
