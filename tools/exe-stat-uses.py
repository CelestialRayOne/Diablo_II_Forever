"""Stat numbers the game's code reads or writes by constant. usage: exe-stat-uses.py [stat ...] prints call sites; without arguments all numbers.
get 1402f5020(unit, stat, layer), add 1402f34f0, list add/set 1402f7c00, base 1402f4... found by the same calling form."""
import sys,os,struct,re,collections
os.environ["DIS_EXE"]="1"; sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
from capstone import Cs,CS_ARCH_X86,CS_MODE_64
md=Cs(CS_ARCH_X86,CS_MODE_64)
GET=[int(x,16) for x in (os.environ.get("CALLEES") or "1402f5020,1402f34f0").split(",")]
REG=os.environ.get("ARG") or "edx"
s,e=0x140001000,0x141cc0000; o=D.v2f(s); buf=D.d[o:o+e-s]
uses=collections.defaultdict(list); p=-1
wide={"edx":("edx","rdx"),"r8d":("r8d","r8")}[REG]
while True:
    p=buf.find(b"\xe8",p+1)
    if p<0 or p+5>len(buf): break
    t=s+p+5+struct.unpack_from("<i",buf,p+1)[0]
    if t not in GET: continue
    v=None
    for back in range(48,2,-1):
        ins=list(md.disasm(buf[p-back:p],s+p-back))
        if not ins or ins[-1].address+ins[-1].size!=s+p: continue
        zero=set(); val=None
        for i in ins:
            a=i.op_str.split(", ")
            if i.mnemonic=="xor" and a[0]==a[1]: zero.add(a[0][:3] if a[0].startswith("r") else a[0]); val=0 if a[0]==REG else val
            elif a[0] in wide:
                m=re.fullmatch(r"(0x[0-9a-f]+|\d+)",a[1]) if len(a)>1 else None
                l=re.fullmatch(r"\[(\w+) \+ (0x[0-9a-f]+|\d+)\]",a[1]) if len(a)>1 and i.mnemonic=="lea" else None
                if i.mnemonic=="mov" and m: val=int(m[1],0)
                elif l and (l[1][:3] in zero or l[1].replace("r","e",1) in zero): val=int(l[2],0)
                else: val=None
        if val is not None: v=val; break
    f=D.func(s+p)
    uses[v].append((s+p,f[0] if f else 0))
want=[int(x,0) for x in sys.argv[1:]]
if want:
    for w in want: print(w,[f"{a:x} in {f:x}" for a,f in uses.get(w,[])])
else: print(sorted((k,len(v)) for k,v in uses.items() if k is not None),"unresolved",len(uses[None]))
