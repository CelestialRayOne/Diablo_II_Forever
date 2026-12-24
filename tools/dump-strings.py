"""Lists the strings of a memory dump with their addresses. usage: dump-strings.py <dump> <out>"""
import re,struct,sys
b=open(sys.argv[1],"rb").read(); pe=struct.unpack_from("<I",b,0x3c)[0]; n=struct.unpack_from("<H",b,pe+6)[0]; opt=struct.unpack_from("<H",b,pe+20)[0]
base=struct.unpack_from("<Q",b,pe+24+24)[0]; secs=[]
for i in range(n):
    o=pe+24+opt+40*i; name=b[o:o+8].rstrip(b"\0").decode("latin1"); vs,va,rs,ro=struct.unpack_from("<4I",b,o+8); secs.append((name,va,vs,ro,rs)); print(name,hex(base+va),hex(vs),"file",hex(ro),hex(rs))
def addr(off):
    for _,va,vs,ro,rs in secs:
        if ro<=off<ro+rs: return base+va+off-ro
    return base+off
with open(sys.argv[2],"w",encoding="utf8") as f:
    k=0
    for m in re.finditer(rb"[\x20-\x7e\t\n]{5,}",b): f.write(f"{addr(m.start()):x}\t{m.group().decode()!r}\n"); k+=1
print(k,"strings")
