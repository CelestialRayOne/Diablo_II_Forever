"""Named constants of the server and client whose number ESR gives to another row. usage: reused-numbers.py"""
import re,glob
D="E:/diablo 2 forever/"
def load(p):
    L=open(p,encoding="latin-1").read().split("\n")
    return [r for r in (l.rstrip("\r").split("\t") for l in L[1:] if l.strip()) if r[0]!="Expansion"]
T={}
for t in("monstats","states","itemstatcost"):
    R=load(D+"mods/esr/data/global/excel/%s.txt"%t); Q=load(D+"run/retail/data/global/excel/%s.txt"%t)
    T[t]={i:(b[0].strip(),R[i][0].strip()) for i,b in enumerate(Q) if b[0].strip() and R[i][0].strip().lower()!=b[0].strip().lower()}
rx=re.compile(r"\bconst (\w+): (u8|u16|u32|i16|i32|usize|i64|UnitId) = (0x[0-9a-fA-F_]+|\d+)\s*;")
for root in("d2-server/crates/*/src","d2-proto/crates/*/src","d2r-client/crates/*/src","d2r-engine/crates/*/src"):
    for f in glob.glob(D+"engine/"+root+"/**/*.rs",recursive=True):
        if "test" in f: continue
        for n,l in enumerate(open(f,encoding="utf-8"),1):
            for m in rx.finditer(l):
                v=int(m[3].replace("_",""),0); name=m[1]
                for t,rows in T.items():
                    if v in rows:
                        key=re.sub(r"[^a-z0-9]","",rows[v][0].lower()); nm=re.sub(r"[^a-z0-9]","",name.lower())
                        words=[w for w in re.split(r"_",name.lower()) if len(w)>3]
                        like=nm in key or key in nm or sum(w in rows[v][0].lower() for w in words)>=1
                        isstate=t=="states" and("STATE" in name); isstat=t=="itemstatcost" and("STAT" in name or "stat" in f)
                        if like or isstate or isstat: print(f"{t} {v} {rows[v][0]} -> {rows[v][1]} : {f[len(D)+7:]}:{n} {name}")
