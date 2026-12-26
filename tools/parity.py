"""Counts PARITY.tsv and writes the progress bar into PROGRESS.md between the parity marks. usage: parity.py [--list <state>]
Lines are `area<TAB>state<TAB>name[<TAB>note]`. States: done, unseen (passes its tests, its visible part was not looked at),
part (some of it is missing or not merged), todo, skip (not needed here, not counted)."""
import pathlib, re, sys
ROOT = pathlib.Path(__file__).resolve().parent.parent
WORTH = {"done": 1.0, "unseen": 0.8, "part": 0.5, "todo": 0.0}
WEIGHT = {"ESR plugins": 35, "Loader features": 20, "Classes and skills": 20, "World and content": 10, "Resurrected's rules": 10, "Online play": 5}
rows = [line.split("\t") for line in (ROOT / "PARITY.tsv").read_text(encoding="utf-8").splitlines() if line and line[0] != "#"]
for row in rows:
    if len(row) < 3 or row[0] not in WEIGHT or row[1] not in (*WORTH, "skip"):
        sys.exit(f"bad line: {row}")
if "--list" in sys.argv:
    want = sys.argv[-1]
    print("\n".join(" | ".join((r[0], *r[2:])) for r in rows if r[1] == want)); sys.exit()

def bar(part, width=40):
    full = int(part * width); return "█" * full + "░" * (width - full)

table, total = [], 0
for area, weight in WEIGHT.items():
    states = [r[1] for r in rows if r[0] == area and r[1] != "skip"]
    part = sum(WORTH[s] for s in states) / len(states)
    total += part * weight / sum(WEIGHT.values())
    table.append(f"| {area} | `{bar(part, 10)}` {part:.0%} | " + " | ".join(str(states.count(s)) for s in WORTH) + f" | {weight}% |")
text = "\n".join([f"## Parity with ESR: {total:.0%}", f"`{bar(total)}` **{total:.0%}**", "",
    "| Area | Progress | Done | Not seen on screen | Partly | Missing | Share |", "|---|---|---|---|---|---|---|", *table])
path = ROOT / "PROGRESS.md"; old = path.read_text(encoding="utf-8")
block = f"<!-- parity -->\n{text}\n<!-- /parity -->"
new = re.sub(r"<!-- parity -->.*<!-- /parity -->", lambda _: block, old, flags=re.S) if "<!-- parity -->" in old else old.replace("\n", f"\n\n{block}\n", 1)
path.write_text(new, encoding="utf-8", newline="\n"); print(text)
