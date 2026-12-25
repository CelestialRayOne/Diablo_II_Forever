"""Column offsets of a data table as the game loads it. usage: exetable.py <a column name of the table> [offset filter, hex]"""
import sys,os,struct,re
os.environ["DIS_EXE"]="1"; sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
from capstone import Cs,CS_ARCH_X86,CS_MODE_64
name=sys.argv[1].encode(); s,e=0x140001000,0x141cc0000; o=D.v2f(s); b=D.d[o:o+e-s]
addrs={D.f2v(m.start()+1) for m in re.finditer(b"\0"+re.escape(name)+b"\0",D.d)}-{None}
funcs=set()
for m in re.finditer(rb"[\x48\x4c]\x8d[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]",b):
    p=m.start()
    if s+p+7+struct.unpack_from("<i",b,p+3)[0] in addrs:
        f=D.func(s+p)
        if f: funcs.add(f)
md=Cs(CS_ARCH_X86,CS_MODE_64); md.skipdata=True
def txt(v):
    f=D.v2f(v)
    if f is None: return None
    m=re.match(rb"[!-~][ -~]{0,60}\0",D.d[f:f+64]); return m.group()[:-1].decode() if m else None
for f in sorted(funcs):
    # follow split function parts for a while
    regs={}; mem={}
    for i in md.disasm(D.d[D.v2f(f[0]):D.v2f(f[0])+0x9000],f[0]):
        if i.mnemonic=="int3" and i.address>f[1]+0x4000: break
        a=i.op_str.split(", ",1)
        if i.mnemonic=="lea" and "rip" in a[1]:
            m=re.search(r"rip ([+-]) (0x[0-9a-f]+)",a[1]); regs[a[0]]=("n",i.address+i.size+int(m[1]+m[2],16))
        elif i.mnemonic=="lea":
            m=re.fullmatch(r"\[(r\w+) ([+-]) (0x[0-9a-f]+|\d+)\]",a[1]); k={"e":"r"}.get(a[0][0],a[0][0])+a[0][1:]
            v=regs.get(m[1]) if m else None
            if v and v[0]=="i": regs[k]=("i",v[1]+int(m[2]+m[3],0))
            else: regs.pop(k,None)
        elif i.mnemonic=="xor" and a[0]==a[-1]: regs["r"+a[0][1:] if a[0][0]=="e" else a[0].rstrip("d")]=("i",0)
        elif i.mnemonic=="mov":
            m=re.fullmatch(r"(?:qword|dword) ptr \[(rbp|rsp)(?: ([+-]) (0x[0-9a-f]+|\d+))?\]",a[0])
            r="r"+a[1][1:] if a[1][0]=="e" else a[1]
            if m:
                at=(m[1],int((m[2] or "+")+(m[3] or "0"),0))
                if re.fullmatch(r"0x[0-9a-f]+|\d+",a[1]): mem[at]=("i",int(a[1],0))
                elif r in regs: mem[at]=regs[r]
                else: mem.pop(at,None)
            elif re.fullmatch(r"r\w+|e\w\w",a[0]):
                d="r"+a[0][1:] if a[0][0]=="e" else a[0].rstrip("d")
                if re.fullmatch(r"0x[0-9a-f]+|\d+",a[1]): regs[d]=("i",int(a[1],0))
                elif r in regs: regs[d]=regs[r]
                else: regs.pop(d,None)
        elif i.mnemonic=="call":
            for r in("rax","rcx","rdx","r8","r9","r10","r11"): regs.pop(r,None)
        elif a[0] in regs and i.mnemonic not in("cmp","test","push"): regs.pop(a[0])
    cols=[]
    for (r,at),v in mem.items():
        if v[0]=="n" and mem.get((r,at+0x10),("",))[0]=="i" and mem.get((r,at+8),("",))[0]=="i":
            t=txt(v[1])
            if t: cols.append((mem[(r,at+0x10)][1],t,mem[(r,at+8)][1]))
    want=int(sys.argv[2],16) if len(sys.argv)>2 else None
    print("loader",hex(f[0]),len(cols),"columns")
    print(" ".join(f"{c[0]:x}={c[1]}" for c in sorted(cols) if want is None or abs(c[0]-want)<=8))
