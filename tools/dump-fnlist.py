"""Decodes the loader's own function table (.fnlist). usage: dump-fnlist.py <dump> <out>"""
import struct,sys,collections
b=open(sys.argv[1],"rb").read(); o=b.index(b"DFNL\x01\0\0\0"); n=struct.unpack_from("<I",b,o+8)[0]
recs=[struct.unpack_from("<6I",b,o+0x40+24*k) for k in range(n)]
print(collections.Counter(hex(r[5]) for r in recs)); print("end",hex(0x40+24*n))
for k in (*range(4,12),*range(n-6,n)): print(k,[hex(x) for x in recs[k]])
blob=b.index(b"App::Initialize\0",o)
print("max fields",[hex(max(r[i] for r in recs)) for i in range(6)])
end=0x40+24*n
print([hex(x) for x in struct.unpack_from("<24I",b,o+end)])
i=blob-o; print("name blob",hex(i),[hex(x) for x in struct.unpack_from("<20I",b,o+(i&~3)-80)])
names=[]; p=blob
while p<o+0x66a30:
    q=b.index(b"\0",p); names.append((p-blob,b[p:q].decode("latin1"))); p=q+1
print(len(names),"names")
with open(sys.argv[2],"w",encoding="utf8") as f:
    for i,(at,s) in enumerate(names): f.write(f"{i}\t{at:x}\t{s}\n")
hooked=sorted((r for r in recs if r[4]),key=lambda r:r[4]); ids=[r[4]&0xffff for r in hooked]
print(len(ids),"hooked, ids",hex(min(ids)),hex(max(ids)),"distinct",len(set(ids)))
for r in hooked[:4]+hooked[-4:]: print([hex(x) for x in r], b[r[2]:r[2]+16].hex(" "))
tail=blob-4*4096
# numbers that look like offsets into the name blob just before it
import itertools
j=i&~3; c=0
for off in range(o,blob-3,4):
    v=struct.unpack_from("<I",b,off)[0]
    if v==names[3][0] and struct.unpack_from("<I",b,off-4)[0]==names[2][0]: print("offset table near",hex(off-o)); c+=1
base=0x140000000
for r in hooked[:3]:
    t=b[r[2]:r[2]+14]; print(hex(base+r[0]),t.hex(" "))
