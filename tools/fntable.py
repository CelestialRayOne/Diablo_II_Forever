"""The game's own function tables in the exe dump. usage: fntable.py <srvst|srvdo|auraev|missdo|misshit|missdmg|address> [first] [last]"""
import sys,os,struct
os.environ["DIS_EXE"]="1"; sys.path.insert(0,os.path.dirname(os.path.abspath(__file__)))
import disasm as D
# auraev: auraeventfunc / itemeventfunc; missdo, misshit, missdmg: pSrvDoFunc, pSrvHitFunc, pSrvDmgFunc
T={"auraev":0x14238e5c0,"missdo":0x142390e80,"misshit":0x142390e80+8*54,"missdmg":0x142390e80+8*126,"srvst":0x14238e5c8+8*41,"srvdo":0x14238e5c8+8*135}
def entry(t,i): return struct.unpack_from("<Q",D.d,D.v2f(t+8*i))[0]
if __name__=="__main__":
    t=T.get(sys.argv[1]) or int(sys.argv[1],16); a=int(sys.argv[2]) if len(sys.argv)>2 else 0; b=int(sys.argv[3]) if len(sys.argv)>3 else a
    for i in range(a,b+1):
        v=entry(t,i); f=D.func(v) if v else None
        print(i,hex(v),"size",(f[1]-f[0]) if f else 0)
