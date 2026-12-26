"""Disassemble D2RCore.dll as dumped. usage: disasm.py <address> [instructions] | disasm.py --calls <address> | disasm.py --str <text>"""
import sys,struct,re
import memlimit
sys.path.insert(0,"E:/diablo 2 forever/run/pytools")
from capstone import *
import os
EXE=os.environ.get("DIS_EXE"); BASE=0x140000000 if EXE else 0xc0de5000000
d=open(r"E:/d2rloader_1.42_beta/process_11616/140000000.D2RLoader.exe" if EXE else r"E:/d2rloader_1.42_beta/process_11616/D2RCore.dll","rb").read()
pe=struct.unpack_from("<I",d,0x3c)[0]; n=struct.unpack_from("<H",d,pe+6)[0]; o=pe+24+struct.unpack_from("<H",d,pe+20)[0]
S=[struct.unpack_from("<8sIIII",d,o+40*i) for i in range(n)]
def f2v(f): return next((BASE+f-rp+va for _,vs,va,rs,rp in S if rp<=f<rp+rs),None)
def v2f(v): return next((v-BASE-va+rp for _,vs,va,rs,rp in S if va<=v-BASE<va+rs),None)
pd=next(s for s in S if s[0].startswith(b".pdata"))
F=[struct.unpack_from("<III",d,pd[4]+12*i) for i in range(pd[1]//12)]
def func(v): return next(((BASE+a,BASE+b) for a,b,_ in F if a<=v-BASE<b),None)
def text(v):
    f=v2f(v)
    if f is None: return ""
    m=re.match(rb"[ -~]{4,90}",d[f:f+90]); return repr(m.group().decode()) if m else ""
def refs(t):
    out=[]
    _,vs,va,rs,rp=S[0]; b=d[rp:rp+rs]
    for i in range(len(b)-4):
        pass
    return out
def callers(t):
    _,vs,va,rs,rp=S[0]; b=d[rp:rp+rs]; out=[]
    for m in re.finditer(rb"[\xe8\xe9]",b):
        i=m.start()
        if i+5<=len(b) and BASE+va+i+5+struct.unpack_from("<i",b,i+1)[0]==t: out.append(BASE+va+i)
    return out
if __name__=="__main__":
    a=sys.argv
    if a[1]=="--calls":
        for c in callers(int(a[2],16)): print(hex(c),[hex(x) for x in func(c) or ()])
    elif a[1]=="--str":
        for m in re.finditer(rb"[ -~]*"+re.escape(a[2].encode())+rb"[ -~]*",d): print(hex(f2v(m.start()) or 0),m.group()[:200])
    else:
        v=int(a[1],16); n=int(a[2]) if len(a)>2 else 120; f=func(v); print("function",[hex(x) for x in f or ()])
        c=Cs(CS_ARCH_X86,CS_MODE_64)
        for i,x in enumerate(c.disasm(d[v2f(v):v2f(v)+n*15],v)):
            if i>=n: break
            t=""
            m=re.search(r"rip ([+-]) (0x[0-9a-f]+)",x.op_str)
            if m:
                q=x.address+x.size+int(m[1]+m[2],16); t=f"; {q:x} {text(q)}"
            print(f"{x.address:x} {x.mnemonic} {x.op_str} {t}")
