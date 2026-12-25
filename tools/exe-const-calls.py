"""Where the game passes a number to a stat or state function, found per function. usage: exe-const-calls.py stat|state <n> [n...]"""
import sys,os,struct,re,collections
os.environ["DIS_EXE"]="1"; sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
from capstone import Cs,CS_ARCH_X86,CS_MODE_64
md=Cs(CS_ARCH_X86,CS_MODE_64); md.skipdata=True
kind=sys.argv[1]; want={int(x,0) for x in sys.argv[2:]}
S=(0x1402f0000,0x1402f9000); STATE={0x1402f5940,0x1402f72f0}
s,e=0x140001000,0x141cc0000; o=D.v2f(s); buf=D.d[o:o+e-s]
hit=set()
for v in want:
    pats=[bytes([0xb8+r])+struct.pack("<I",v) for r in range(8)]
    for q in pats:
        p=-1
        while True:
            p=buf.find(q,p+1)
            if p<0: break
            hit.add((s+p,v))
    if v<128:
        for m in re.finditer(b"\x8d[\x40-\x7f]"+re.escape(bytes([v])),buf): hit.add((s+m.start(),v))
        for m in re.finditer(b"\x8d[\x44\x4c\x54\x5c\x64\x6c\x74\x7c].",buf): pass
    else:
        for m in re.finditer(b"\x8d[\x80-\xbf]"+re.escape(struct.pack("<I",v)),buf): hit.add((s+m.start(),v))
out=collections.defaultdict(list)
for a,v in sorted(hit):
    k=0; lines=[]
    for i in md.disasm(buf[a-s:a-s+160],a):
        if i.mnemonic=="call" and i.op_str.startswith("0x"):
            t=int(i.op_str,16)
            if (t in STATE) if kind=="state" else (S[0]<=t<S[1] and t not in STATE):
                f=D.func(a); out[v].append(f"{a:x} in {f[0] if f else 0:x} -> {t:x}"); break
            k+=1
            if k==2: break
        if i.mnemonic in("ret","jmp"): break
for v in sorted(want): print(v,len(out[v]),out[v][:14])
