"""Run one test binary in parallel parts. usage: shard-tests.py <exe> <cwd> <log> <parts> [--ignored] [filter...] [-left-out...]
Each part is its own process with 2 threads. Names every failure and prints the totals."""
import os,re,subprocess,sys,threading
from concurrent.futures import ThreadPoolExecutor
R="E:/diablo 2 forever/"
exe,cwd,log,parts=sys.argv[1:4]+[int(sys.argv[4])]
exe=os.path.abspath(exe.rstrip("*")); cwd=os.path.abspath(cwd)
ignored="--ignored" in sys.argv; skip=[a[1:] for a in sys.argv[5:] if a[0]=="-" and a!="--ignored"]; filters=[a for a in sys.argv[5:] if a[0]!="-"]
env=dict(os.environ); env.setdefault("D2_SERVER_TEST_DATA_D2R","F:/Diablo II Resurrected"); env.setdefault("D2_SERVER_ESR_MODS_DIR",R+"mods")
env.setdefault("D2R_GAME","F:/Diablo II Resurrected"); env.setdefault("D2R_GAME_FILES",R+"run/d2r-cache")
flags=["--ignored"] if ignored else []
names=[l[:-6] for l in subprocess.run([exe,"--list",*flags,*filters],env=env,cwd=cwd,capture_output=True,text=True).stdout.splitlines() if l.endswith(": test") and not any(x in l for x in skip)]
batches=[names[i::parts*6] for i in range(parts*6)]
open(log,"w").close(); saving=threading.Lock()
def run(b):
    """One part; its output is saved at once, so a stopped run keeps what it has."""
    if not b: return ""
    p=subprocess.run([exe,"--exact","--test-threads=2",*flags,*b],env=env,cwd=cwd,capture_output=True,text=True,encoding="utf-8",errors="replace",creationflags=subprocess.BELOW_NORMAL_PRIORITY_CLASS)
    text=p.stdout+p.stderr+f"\nexit {p.returncode}\n"
    with saving, open(log,"a",encoding="utf-8") as f: f.write(text)
    return text
with ThreadPoolExecutor(parts) as pool: out=list(pool.map(run,batches))
text="".join(out)
got=dict(re.findall(r"^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)",text,re.M))
bad=sorted(n for n,v in got.items() if v=="FAILED")
print(os.path.basename(exe),len(names),"listed;",*(f"{v} {sum(x==v for x in got.values())}" for v in("ok","FAILED","ignored")),"; no result",len(names)-len(got))
for n in bad: print("FAILED",n)
for n in [n for n in names if n not in got][:20]: print("NO RESULT",n)
