"""Direct callers of a function in the exe dump. usage: callers.py <address>"""
import sys,os,struct
os.environ.setdefault("DIS_EXE","1"); sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
t=int(sys.argv[1],16); d=D.d; s=0x140001000; e=0x141cc0000
o=D.v2f(s); buf=d[o:o+e-s]; p=-1
while True:
    p=buf.find(b"\xe8",p+1)
    if p<0 or p+5>len(buf): break
    if s+p+5+struct.unpack_from("<i",buf,p+1)[0]==t:
        f=D.func(s+p); print(hex(s+p),"in",hex(f[0]) if f else "?")
