"""Stats and states the game's code names by number that no constant of the server names."""
import subprocess,re,os,glob
def nums(callees):
    env=dict(os.environ,CALLEES=callees)
    o=subprocess.run(["python","tools/exe-stat-uses.py"],capture_output=True,text=True,env=env).stdout
    return {int(a):int(b) for a,b in re.findall(r"\((\d+), (\d+)\)",o)}
stats=nums("1402f5020,1402f7d10,1402f48c0,1402f34f0,1402f5c60,1402f7300,1402f7940,1402f61c0,1402f5810,143e2d4ba")
states=nums("1402f5940,1402f72f0,1403351b0,1403354c0")
have=set(); 
for root in ("d2-server/crates/*/src","d2-proto/crates/*/src"):
  for f in glob.glob("engine/"+root+"/**/*.rs",recursive=True):
    if "test" in f or "vectors" in f: continue
    for l in open(f,encoding="utf-8"):
        m=re.search(r"const (\w+): \w+ = (0x[0-9A-Fa-f]+|\d+);",l)
        if m: have.add(int(m[2],0))
        m=re.search(r"\((\d+), \"\w+\"",l)
def names(t):
    L=open("run/retail/data/global/excel/%s.txt"%t,encoding="latin-1").read().split("\n")
    return [l.split("\t")[0] for l in L[1:] if l.strip() and not l.startswith("Expansion")]
for label,s,t in(("stat",stats,"itemstatcost"),("state",states,"states")):
    n=names(t); print(label,[(k,n[k],c) for k,c in sorted(s.items()) if k<len(n) and k not in have])
