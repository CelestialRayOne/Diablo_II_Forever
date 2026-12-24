"""Compare row order of the original tables with ESR's: which original rows moved or vanished."""
import sys
R="E:/diablo 2 forever/run/retail/data/global/excel/"; M="E:/diablo 2 forever/mods/esr/data/global/excel/"
def load(p):
    L=open(p,encoding="latin-1").read().split("\n"); h=L[0].rstrip("\r").split("\t")
    rows=[l.rstrip("\r").split("\t") for l in L[1:] if l.strip("\r\n\t")]
    return h,rows
for bank in ("","base/"):
  print("==",bank or "warlock")
  for f in "states skills missiles monstats monstats2 itemstatcost overlay objects levels lvlprest lvltypes superuniques charstats itemtypes montype properties sounds events monumod pettype setitems uniqueitems".split():
    try: (rh,r),(mh,m)=load(R+bank+f+".txt"),load(M+bank+f+".txt")
    except OSError as e: print(f,"-",e.strerror, e.filename.split("excel/")[1]); continue
    nr=[x[0].lower() for x in r]; nm=[x[0].lower() for x in m]
    moved=[(i,n,nm[i] if i<len(nm) else None) for i,n in enumerate(nr) if i>=len(nm) or nm[i]!=n]
    newc=[c for c in mh if c not in rh]; lost=[c for c in rh if c not in mh]
    print(f"{f}: original {len(r)}, ESR {len(m)}, differing ids {len(moved)}, {"moved "+str(moved) if len(sys.argv)>1 else "first "+str(moved[:4])}, new cols {newc[:8]}, missing cols {lost[:8]}")
