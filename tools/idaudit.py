"""List fixed state/stat/missile/skill/monster ids in the Rust code whose row differs between the original tables and ESR.

usage: python tools/idaudit.py [server|client|engine]    One line per constant: file:line, id, original name -> ESR name,
and the id ESR gives the original name now ("gone" = no such row)."""
import re,sys
from pathlib import Path
R=Path(__file__).resolve().parent.parent
X="data/global/excel/"
def names(root,f):
    L=(R/root/X/f).read_text(encoding="latin-1").split("\n")
    return [l.split("\t")[0].strip().lower() for l in L[1:] if l.strip("\r\n\t")]
T={k:(names("run/retail",k+".txt"),names("mods/esr",k+".txt")) for k in("states","itemstatcost","missiles","skills","monstats","overlay","monstats2")}
SRC={"server":["engine/d2-server/crates/d2-server-game/src"],"client":["engine/d2r-client/src"],"engine":["engine/d2r-engine/crates"]}
KIND=[(r"OVERLAY","overlay"),(r"MISSILE|_MISS\b|^MISS","missiles"),(r"^(PASSIVE_)?STAT_|_STAT$","itemstatcost"),(r"STATE","states"),(r"SKILL","skills"),(r"MONSTER|_CLASS$|MONCLASS","monstats")]
MOD={"stat":"itemstatcost","cstat":"itemstatcost","skill":"skills","missile":"missiles","state":"states","overlay":"overlay"}
c=re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?const ([A-Z][A-Z0-9_]*)\s*:\s*(?:u8|u16|u32|i16|i32|i64|usize)\s*=\s*(0x[0-9A-Fa-f_]+|[0-9_]+)\s*;")
m=re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod ([a-z_]+)\s*\{")
out={}
for root in SRC[sys.argv[1] if len(sys.argv)>1 else "server"]:
    for p in sorted((R/root).rglob("*.rs")):
        rel=str(p.relative_to(R/root)).replace("\\","/")
        if re.search(r"tests?(\.rs|/)|vectors",rel): continue
        mod=None; body=p.read_text(encoding="utf-8",errors="replace").split("\n")
        for i,l in enumerate(body,1):
            if re.match(r"^#\[cfg\(test\)\]",l) and i<len(body) and "mod tests {" in body[i]: break
            if g:=m.match(l): mod=g[1]
            if l=="}": mod=None
            if not (g:=c.match(l)): continue
            n,v=g[1],int(g[2].replace("_",""),0)
            kind=MOD.get(mod) or next((k for pat,k in KIND if re.search(pat,n)),None)
            if not kind: continue
            a,b=T[kind]
            if v>=len(a) or (v<len(b) and a[v]==b[v]): continue
            now=b.index(a[v]) if a[v] in b else "gone"
            out.setdefault((kind,v,a[v],b[v] if v<len(b) else None,now),[]).append(f"{rel}:{i} {n}")
for (k,v,a,b,now),w in sorted(out.items()): print(f"{k} {v}: {a!r} -> {b!r}, original now {now}\n    "+"\n    ".join(w))
print(len(out),"ids")
