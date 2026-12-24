"""Extracts the files named in an MPQ's listfile. usage: mpq-extract.py <mpq> <outdir>"""
import struct,zlib,bz2,os,sys
b=open(sys.argv[1],"rb").read(); out=sys.argv[2]
hdr=struct.unpack_from("<4sIIHHIIII",b,0); SS=512<<hdr[4]; M=0xffffffff
tab=[0]*0x500; seed=0x100001
for i in range(256):
    for j in range(5):
        seed=(seed*125+3)%0x2AAAAB; t=(seed&0xffff)<<16; seed=(seed*125+3)%0x2AAAAB; tab[i+j*256]=t|(seed&0xffff)
def h(s,t):
    a,e=0x7FED7FED,0xEEEEEEEE
    for c in s.upper().encode(): a=tab[(t<<8)+c]^((a+e)&M); e=(c+a+e+(e<<5)+3)&M
    return a
def dec(d,k):
    e=0xEEEEEEEE; o=[]; n=len(d)//4
    for v in struct.unpack("<%dI"%n,d[:n*4]):
        e=(e+tab[0x400+(k&255)])&M; v^=(k+e)&M; o.append(v); k=(((~k<<21)+0x11111111)|(k>>11))&M; e=(v+e+(e<<5)+3)&M
    return struct.pack("<%dI"%n,*o)+d[n*4:]
u=lambda d:struct.unpack("<%dI"%(len(d)//4),d)
ht=u(dec(b[hdr[5]:hdr[5]+16*hdr[7]],h("(hash table)",3))); bt=u(dec(b[hdr[6]:hdr[6]+16*hdr[8]],h("(block table)",3)))
def un(d,want):
    if len(d)>=want or not d: return d
    return {2:zlib.decompress,0x10:bz2.decompress}[d[0]](d[1:])
def read(n):
    a,c=h(n,1),h(n,2)
    x=next((ht[4*i+3] for i in range(hdr[7]) if ht[4*i]==a and ht[4*i+1]==c),None)
    if x is None: raise KeyError(n)
    off,cs,us,fl=bt[4*x:4*x+4]; key=None
    if fl&0x10000:
        key=h(n.replace("\\","/").split("/")[-1],3)
        if fl&0x20000: key=((key+off)&M)^us
    if fl&0x01000000 or not fl&0x200:
        d=b[off:off+cs]; d=dec(d,key) if key is not None else d; return un(d,us)
    ns=(us+SS-1)//SS; ot=b[off:off+4*(ns+1)]
    if key is not None: ot=dec(ot,(key-1)&M)
    o=u(ot); r=[]
    for i in range(ns):
        d=b[off+o[i]:off+o[i+1]]; d=dec(d,(key+i)&M) if key is not None else d; r.append(un(d,min(SS,us-i*SS)))
    return b"".join(r)
lst=read("(listfile)").decode().split("\n")
for n in filter(None,(x.strip() for x in lst)):
    try: d=read(n)
    except Exception as ex: print("FAILED",n,repr(ex)); continue
    p=os.path.join(out,n.replace("\\","/")); assert ".." not in p.split("/")
    os.makedirs(os.path.dirname(p),exist_ok=True); open(p,"wb").write(d); print(len(d),n)
