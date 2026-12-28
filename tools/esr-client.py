"""Starts the ESR server and the graphical client on this PC, plays a scripted route and keeps screenshots.
usage: [ESR_SAVE=file] [ESR_WARP=level] [ESR_CAP=seconds in the game] [ESR_SEED=game seed] [ESR_SIZE=1280x720] [ESR_LAG=ping,jitter,loss%] [ESR_CUT=at,for in seconds] esr-client.py [class 0-7] [steps file]     output: run/esr-client/<class>/
With ESR_MENU=1 nothing is hosted or joined: the steps file is played on the client's own window from the main menu on,
"seconds click|right|move x y", "... wheel n", "... key name", "... type text" and "... shot name", in points of 1280x720.
With ESR_HEADLESS=1 a player without a window plays a fixed route instead and writes D2R_HAND_LOG.
The server listens on 127.0.0.1 only. The client keeps its settings and caches in run/client-home.
Its memory and the machine's are written to memory.csv; past one of the STOP limits it is ended, so that it cannot take
the machine down. ESR_STOP_LOAD=percent lowers the machine limit, to see it work."""
import ctypes,json,os,re,subprocess,sys,threading,time
from pathlib import Path
R=Path("E:/diablo 2 forever"); LANE=os.environ.get("LANE"); W=R/"lanes"/LANE if LANE else R; sys.path.insert(0,str(R/"engine/d2r-client/scripts"))
from gpu_harness.serve_control import ServeControl
from gpu_harness.common import base_env
GAME=Path("F:/Diablo II Resurrected"); MODS=Path(os.environ.get("ESR_MODS",str(R/"mods"))); HOME=R/("run/client-home"+("-"+LANE if LANE else ""))
cls=int(sys.argv[1]) if len(sys.argv)>1 else 0
name=["Amy","Sory","Necky","Pally","Barby","Druey","Assy","Locky"][cls]; name=os.environ.get("ESR_NAME",name); port=4100+cls+(10*(1+sorted(p.name for p in (R/"lanes").iterdir()).index(LANE)) if LANE else 0); cap=int(os.environ.get("ESR_CAP","60")); JOIN=int(os.environ.get('JOIN_S','60'))
out=R/f"run/esr-client{'-'+LANE if LANE else ''}/{cls}"; saves=out/"d2r-saves"; frames=out/"frames"
for d in(saves,frames,HOME): d.mkdir(parents=True,exist_ok=True)
for f in [*frames.glob("*.png"),*saves.glob(f"{name}.d2s*")]: f.unlink()  # a backup of the last run's hero blocks the new one's save
steps=out/"steps.txt"
steps.write_text(Path(sys.argv[2]).read_text() if len(sys.argv)>2 else """town 600 AwaitLevel 1
town_shot 4000 Shot
bag 300 Panel 1
bag_shot 1500 Shot
bag_off 300 Panel 0
walk 300 Walk 8 6
walk_shot 2500 Shot
report 500 Report
leave 500 Leave
""")
exe=lambda repo,n: W/f"engine/target/{repo}/x86_64-pc-windows-msvc/debug/{n}.exe"
class Server(ServeControl):
    """ESR goes in as an extra argument; the helper has no option for it."""
    def __init__(s,*a,**k):
        real=subprocess.Popen
        def popen(argv,*x,**y): return real([*argv,"--debug-commands","--mods-dir",str(MODS)],*x,**y)
        subprocess.Popen=popen
        try: super().__init__(*a,**k)
        finally: subprocess.Popen=real
STOP_MB=8192                                             # private memory of the client
STOP_LOAD=min(88,int(os.environ.get("ESR_STOP_LOAD","88")))  # percent of the physical memory in use
STOP_FREE_MB=6144                                        # memory the machine can still promise (RAM and page file)
class Machine(ctypes.Structure): _fields_=[("size",ctypes.c_uint32),("load",ctypes.c_uint32)]+[(n,ctypes.c_uint64) for n in "ram ram_free all all_free c d e".split()]
class Counters(ctypes.Structure): _fields_=[("size",ctypes.c_uint32),("faults",ctypes.c_uint32)]+[(n,ctypes.c_size_t) for n in "peak_resident resident a b c d private peak_private".split()]
def end(process):
    """The client's own warm server goes with it."""
    subprocess.run(["taskkill","/T","/F","/PID",str(process.pid)],capture_output=True); process.wait()
def past(private,load,free):
    """The limit that is passed, in words, or None."""
    if private>STOP_MB: return f"it took {private} MB, the limit is {STOP_MB}"
    if load>STOP_LOAD: return f"{load} % of the machine's memory is in use, the limit is {STOP_LOAD}"
    if free<STOP_FREE_MB: return f"the machine can promise only {free} MB more, the limit is {STOP_FREE_MB}"
def watch(process,path):
    c=Counters(); c.size=ctypes.sizeof(c); m=Machine(); m.size=ctypes.sizeof(m); row=0
    kernel=ctypes.windll.kernel32; read=kernel.K32GetProcessMemoryInfo; read.argtypes=[ctypes.c_void_p,ctypes.c_void_p,ctypes.c_uint32]
    with open(path,"w") as f:
        f.write("second,private MB,resident MB,machine load %,machine free commit MB\n")
        while process.poll() is None:
            read(int(process._handle),ctypes.byref(c),c.size); kernel.GlobalMemoryStatusEx(ctypes.byref(m))
            now=time.time()-t0; why=past(c.private>>20,m.load,m.all_free>>20)
            if why: end(process)
            if why or now>=row: f.write(f"{now:.0f},{c.private>>20},{c.resident>>20},{m.load},{m.all_free>>20}\n"); f.flush(); row=now+1
            if why: say("the client was ended:",why)
            time.sleep(0.25)
sys.path.insert(0,str(Path(__file__).parent))
from lag_proxy import Cut,Lag
CUT=[float(x) for x in os.environ["ESR_CUT"].split(",")] if os.environ.get("ESR_CUT") else None
LAG=[float(x) for x in os.environ["ESR_LAG"].split(",")] if os.environ.get("ESR_LAG") else None; join=port+(100 if LAG or CUT else 0); lag=None
def debug(cmd):
    """A monster with "life" gets that life once it stands there."""
    if cmd["op"]!="spawn-monster" or "life" not in cmd: return server.send({"cmd":"debug","name":name,**cmd})
    try: server.debug("monster",name,guid=server.debug(name=name,**cmd)["guid"],life=cmd["life"])
    except Exception as e: say("not placed:",e)
t0=time.time(); say=lambda *a: print(f"[{time.time()-t0:5.1f}]",*a,flush=True)
MENU=bool(os.environ.get("ESR_MENU"))
KEYS={"enter":0x0D,"esc":0x1B,"tab":0x09,"back":0x08,"space":0x20,"left":0x25,"up":0x26,"right":0x27,"down":0x28,"delete":0x2E}
def play_menu(client):
    """Messages to the client's window alone: it needs no focus, and the user's mouse stays free."""
    import win32api,win32gui,win32process,win32ui
    from PIL import Image
    ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
    def window():
        found=[]
        win32gui.EnumWindows(lambda h,_: found.append(h) if win32gui.IsWindowVisible(h) and win32process.GetWindowThreadProcessId(h)[1]==client.pid else None,None)
        area=lambda h: (lambda r: (r[2]-r[0])*(r[3]-r[1]))(win32gui.GetWindowRect(h))
        return max(found,key=area,default=None)
    def shot(h,path):
        """The client area as the desktop shows it, also behind other windows."""
        _,_,w,hh=win32gui.GetClientRect(h); dc=win32gui.GetDC(h); src=win32ui.CreateDCFromHandle(dc); mem=src.CreateCompatibleDC(); bmp=win32ui.CreateBitmap()
        bmp.CreateCompatibleBitmap(src,w,hh); mem.SelectObject(bmp); ctypes.windll.user32.PrintWindow(h,mem.GetSafeHdc(),3)
        Image.frombuffer("RGB",(w,hh),bmp.GetBitmapBits(True),"raw","BGRX",0,1).save(path)
        win32gui.DeleteObject(bmp.GetHandle()); mem.DeleteDC(); src.DeleteDC(); win32gui.ReleaseDC(h,dc)
    while client.poll() is None and not window(): time.sleep(0.2)
    say("window"); n=0
    for line in steps.read_text().splitlines():
        if not line.strip() or line.startswith("#"): continue
        wait,what,*rest=line.split(" ",2); arg=rest[0] if rest else ""
        try: client.wait(timeout=float(wait)); return
        except subprocess.TimeoutExpired: pass
        h=window()
        if h is None: say("no window at",line); return
        post=lambda m,w,l=0: win32gui.PostMessage(h,m,w,l)
        _,_,w,hh=win32gui.GetClientRect(h)
        if what in("click","right","move"):
            x,y=(int(float(v)*k) for v,k in zip(arg.split(),(w/1280,hh/720))); at=win32api.MAKELONG(x,y)
            def stay(seconds):
                """Windows puts the place of the real mouse in between, above all after a button."""
                end=time.time()+seconds
                while time.time()<end: post(0x200,0,at); time.sleep(0.01)
            stay(0.25); down={"click":0x201,"right":0x204}.get(what)
            if down: post(down,1 if what=="click" else 2,at); stay(0.12); post(down+1,0,at); stay(0.1)
        elif what=="wheel":
            sx,sy=win32gui.ClientToScreen(h,(w//2,hh//2)); post(0x20A,win32api.MAKELONG(0,int(arg)*120),win32api.MAKELONG(sx,sy))
        elif what in("key","type"):
            for key in [KEYS[arg]] if arg in KEYS else [win32api.VkKeyScan(c)&0xFF for c in arg]:
                post(0x100,key,1); time.sleep(0.05); post(0x101,key,0xC0000001-(1<<32))
        elif what=="shot": n+=1; shot(h,frames/f"{n:02}-{arg}-ui.png"); say("shot",arg)
        else: sys.exit(f"unknown step: {line}")
CLIENT=exe("d2r-client","d2r-client")
fast=Path(str(CLIENT).replace("debug","release"))
if fast.exists(): CLIENT=fast  # the release build runs at game speed
CLIENT=Path(os.environ.get("ESR_CLIENT",CLIENT))
def stale(program):
    """The first source file changed after the build of `program`, from the list cargo writes beside it."""
    built=program.stat().st_mtime
    for name in re.split(r"(?<!\\) ",program.with_suffix(".d").read_text().split(": ",1)[1].strip()):
        source=Path(name.replace("\\ "," "))
        if ".git" in source.parts: continue  # only the commit that the program names itself by
        if not source.exists() or source.stat().st_mtime>built: return source
for program in (CLIENT,exe("d2-server","d2-server")):
    if source:=stale(program): sys.exit(f"stale: {program.name} ({program.parent.name}) is older than {source}; build it again")
server=Server(exe("d2-server","d2-server"),GAME,out/"server"); client=None; rc=None
try:
    server.wait_ready(timeout_s=120); say("server ready")
    if os.environ.get("ESR_SAVE"): (saves/f"{name}.d2s").write_bytes(Path(os.environ["ESR_SAVE"]).read_bytes())  # named like the class's character
    else:
        server.send({"cmd":"create-character","id":"new","name":name,"class":cls,"seed":7})
        made=server.wait_event(lambda e:e.get("id")=="new",timeout_s=30,label="created")
        (saves/f"{name}.d2s").write_bytes(bytes.fromhex(made["save"]))
    if not MENU: server.host(port,game_name="Esr",difficulty="normal",game_seed=int(os.environ["ESR_SEED"]) if os.environ.get("ESR_SEED") else None)
    say("no game" if MENU else "hosting")
    if LAG: lag=Lag(join,port,*LAG); say("lag",*LAG)
    if CUT: lag=Cut(join,port,*CUT)
    env=base_env({"LOCALAPPDATA":HOME,"APPDATA":HOME,"D2R_GAME":GAME,"D2R_STABLE_PATH":"0","D2R_NO_STAR_PROMPT":"1",
        "D2R_COOKIE_PATH":Path(os.environ["LOCALAPPDATA"])/"Blizzard Entertainment/ClientSdk/cookie.bin",
        "D2R_DXC_DIR":R/"run/dxc","D2R_TRANSLATOR":R/"engine/target/dxbc-shader-translator/x86_64-pc-windows-msvc/release/dxbc-shader-translator.exe",
        "D2R_TCPIP_SERVER_EXE":exe("d2-server","d2-server"),"D2R_WINDOW_SIZE":os.environ.get("ESR_SIZE","1280x720"),"RUST_BACKTRACE":"1"})
    if MENU: env["D2R_POSTED_MOUSE"]="1"
    if not MENU: env.update({k:str(v) for k,v in {"D2R_TCPIP_AUTO":f"join:{name}:127.0.0.1:{join}","D2R_TCPIP_AUTO_GAMES":"1",
        "D2R_CLIENT_MOVE_SCRIPT":"steps","D2R_MOVE_STEPS":steps,"D2R_CLIENT_MOVE_SCRIPT_DUMP":frames,"D2R_MOVE_TRACE":"1","D2R_HAND":"up:0.1",
        "D2R_MOVE_STEP_TIMEOUT_MS":"20000","D2R_MOVE_DEADLINE_MS":"150000","D2R_CLIENT_EXIT_AFTER_WORLD_S":cap}.items()})
    env.update({k:v for k,v in os.environ.items() if k.startswith("D2R_")})  # one-off switches from the caller
    with open(out/"client.log","wb") as log:
        play=["headless-play",f"127.0.0.1:{join}",name,str(cls),str(saves/f"{name}.d2s"),env["D2R_HAND_LOG"]] if os.environ.get("ESR_HEADLESS") else ["realm","--test-drivers"]
        client=subprocess.Popen([str(CLIENT),"--mods-dir",str(MODS),"--d2r",*play],cwd=out,env=env,stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT)
        threading.Thread(target=watch,args=(client,out/"memory.csv"),daemon=True).start()
        try:
            if MENU: play_menu(client); end(client)
            deadline=time.time()+JOIN; joined=False
            while time.time()<deadline and client.poll() is None and not joined:
                try: server.wait_player_joined(name,timeout_s=2); joined=True; say("player joined")
                except TimeoutError: pass
                else:
                    if os.environ.get("ESR_WARP"):
                        time.sleep(float(os.environ.get("ESR_WARP_S","12"))); server.send({"cmd":"debug","op":"warp","name":name,"level":int(os.environ["ESR_WARP"])}); say("warped")
                    for op in os.environ.get("ESR_DEBUG","").split(";"):  # "seconds {json};…" after the join
                        if not op.strip(): continue
                        wait,cmd=op.strip().split(" ",1)
                        try: client.wait(timeout=float(wait)); break  # an ended client leaves its slot at once
                        except subprocess.TimeoutExpired: debug(json.loads(cmd))
            rc=client.wait(timeout=cap+30 if joined else 1)
        except subprocess.TimeoutExpired: say("client did not end; stopping it")
finally:
    if client and client.poll() is None: end(client)
    server.shutdown()
    if lag: lag.close()
    if LAG: say("lag: chunks",lag.chunks,"losses",lag.losses)
say("client exit",rc,"; shots:",*[p.name for p in sorted(frames.glob("*.png"))])
