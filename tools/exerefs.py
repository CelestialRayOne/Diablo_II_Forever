"""Instructions of the game that point at an address (rip relative). usage: exerefs.py <address> [...]"""
import sys,os,struct
os.environ["DIS_EXE"]="1"; sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
s,e=0x140001000,0x141cc0000; o=D.v2f(s); b=D.d[o:o+e-s]
import array
want={int(a,16) for a in sys.argv[1:]}
for k in range(4):
    n=(len(b)-k)//4; v=struct.unpack_from(f"<{n}i",b,k)
    for i,x in enumerate(v):
        at=s+k+4*i
        for tail in(0,1,2,4):
            if at+4+tail+x in want:
                f=D.func(at); print(hex(at+4+tail+x),"used at",hex(at-3),"in",hex(f[0]) if f else None)
