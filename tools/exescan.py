"""Scan a range of the game exe dump for instructions matching a regex. usage: exescan.py <from> <to> <regex> [context]"""
import sys,os,re
os.environ.setdefault("DIS_EXE","1"); sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
from capstone import Cs,CS_ARCH_X86,CS_MODE_64
md=Cs(CS_ARCH_X86,CS_MODE_64); md.skipdata=True
a,b=int(sys.argv[1],16),int(sys.argv[2],16); rx=re.compile(sys.argv[3]); n=int(sys.argv[4]) if len(sys.argv)>4 else 0
o=D.v2f(a); rows=[f"{i.address:x} {i.mnemonic} {i.op_str}" for i in md.disasm(D.d[o:o+b-a],a)]
for k,r in enumerate(rows):
    if rx.search(r):
        for x in rows[max(0,k-n):k+n+1]: print(x)
        if n: print("--")
