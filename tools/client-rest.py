"""Runs the client tests that run/client-test*.log do not show as finished, within a time limit. Usage: client-rest.py <seconds>"""
import glob,os,re,subprocess,sys,time
R="E:/diablo 2 forever/"; os.chdir(R+"engine/d2r-client")
env=dict(os.environ,D2R_GAME="F:/Diablo II Resurrected",D2R_GAME_FILES=R+"run/d2r-cache")
exe=max(glob.glob(R+"engine/target/d2r-client/x86_64-pc-windows-msvc/debug/deps/d2r_client_core-*.exe"),key=os.path.getmtime)
names=[l[:-6] for l in subprocess.run([exe,"--list"],env=env,capture_output=True,text=True).stdout.splitlines() if l.endswith(": test")]
done=set()
for f in glob.glob(R+"run/client-test*.log"):
    done|=set(re.findall(r"^test (\S+)(?: - should panic)? \.\.\. (?:ok|FAILED|ignored)",open(f,encoding="utf-8",errors="replace").read(),re.M))
rest=[n for n in names if n not in done and not re.match("item_sounds|cast_sounds|bestiary_check",n)]
print(os.path.basename(exe),len(names),"tests,",len(rest),"to run",flush=True)
end=time.time()+int(sys.argv[1]); log=open(R+f"run/client-test-{int(time.time())}.log","w",encoding="utf-8")
low=subprocess.BELOW_NORMAL_PRIORITY_CLASS
for i in range(0,len(rest),25):
    if time.time()>end: print("time up"); break
    p=subprocess.run([exe,"--exact","--test-threads=1",*rest[i:i+25]],env=env,capture_output=True,text=True,encoding="utf-8",errors="replace",creationflags=low)
    log.write(p.stdout+p.stderr); log.flush()
    for l in p.stdout.splitlines():
        if l.endswith("FAILED") and l.startswith("test "): print(l,flush=True)
print("batches done",min(i+25,len(rest)),"of",len(rest))
