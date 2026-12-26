"""Plays the same route in the graphical client over connections of different quality and counts what the player sees.
usage: [ESR_HEADLESS=1] lag-test.py [ping,jitter,loss%[,outage s,seed] ...]      without arguments: a good line, 50, 150, 300 ms and a lossy 150 ms
With ESR_HEADLESS=1 a player without a window plays (the network side is the same); he does not know the walls.
One line per connection:
  moved      subtiles the hero was drawn over
  jumps      frames where the drawn hero moved much farther than running allows, and the farthest of them
  too fast   share of the time the hero was drawn over 1.4 times the usual speed, which is how a correction looks
  resets     the server put the hero elsewhere (0x15), and how far the drawing was off (median and worst)
  checks     position checks from the server, and how far each moved the drawn hero (worst)
  off course distance from a new server position to the nearest place the hero was drawn in the two seconds before:
             the real desync, whatever the ping
  casts      right clicks whose skill was shown, and how long that took (median and worst)
  monsters   how often a drawn monster moved over 3 subtiles from one frame to the next, per minute with one monster in
             view, and the farthest; the place comes from its picture, so a good line has a few of these too
  lost       packets lost; each one stops the line for a resend, as TCP does
  apart      drawn hero to the client's last known server position, median and worst: grows with ping by itself"""
import csv,os,re,statistics as st,subprocess,sys
from pathlib import Path
R=Path("E:/diablo 2 forever"); LANE=os.environ.get("LANE"); W=R/"lanes"/LANE if LANE else R; OUT=R/("run/esr-client"+("-"+LANE if LANE else "")); sets=sys.argv[1:] or ["0,0,0","50,5,0","150,15,0","300,30,0","300,30,1","300,30,3"]
FASTEST=30  # subtiles a second; faster than any run
def number(p): return tuple(float(x) for x in p.split(","))
def far(a,b): return ((a[0]-b[0])**2+(a[1]-b[1])**2)**.5
report=[]
for lag in sets:
    log=W/f"run/lag-{lag.replace(',','-')}.csv"; log.unlink(missing_ok=True)
    env=dict(os.environ,ESR_LAG=lag,ESR_SAVE=os.environ.get("ESR_SAVE",str(R/"run/spinner.d2s")),ESR_NAME=os.environ.get("ESR_NAME","Spinner"),
        ESR_WARP="2",ESR_WARP_S="10",D2R_HAND_LOG=str(log),D2R_CLIENT_EXIT_AFTER_WORLD_S="75",D2R_CLIENT_MOVE_SCRIPT_DUMP_MS="600000")
    out=subprocess.run([sys.executable,str(W/"tools/esr-client.py"),"4",os.environ.get("LAG_STEPS",str(R/"run/steps-lag.txt"))],env=env,capture_output=True,text=True).stdout
    (W/f"run/lag-{lag.replace(',','-')}.log").write_bytes(text:=(OUT/"4/client.log").read_bytes())
    text=text.decode("utf8","replace")
    if not log.exists(): report.append(f"{lag:>12}  no route played: {out[-200:]!r}"); print(report[-1],flush=True); continue
    lines=open(log).read().splitlines(); first=max(i for i,l in enumerate(lines) if l.startswith("ms,"))  # every script starts with the names
    rows=[(float(r["ms"]),(float(r["hero_x"]),float(r["hero_y"])),(float(r["server_x"]),float(r["server_y"]))) for r in csv.DictReader(lines[first:]) if r["server_y"]]
    steps=[(far(a[1],b[1]),b[0]-a[0]) for a,b in zip(rows,rows[1:])]
    jumps=[d for d,ms in steps if d>1+FASTEST*ms/1000]
    # speed over a tenth of a second against the usual running speed: a correction shows as a burst or a step back
    window=[]; j=0
    for i,(ms,h,_) in enumerate(rows):
        while rows[j][0]<ms-100: j+=1
        if j and ms-rows[j-1][0]<200: window.append(far(h,rows[j-1][1])*1000/(ms-rows[j-1][0]))
    run=st.median([v for v in window if v>2] or [0]); hurried=sum(v>1.4*run for v in window)/max(len(window),1)*100
    # every new server position against what was drawn in the two seconds before it: the hero should have been there
    off=[]; j=0
    for i,(ms,_,s) in enumerate(rows):
        while rows[j][0]<ms-2000: j+=1
        if i and s!=rows[i-1][2]: off.append(min(far(s,h) for _,h,_ in rows[j:i+1]))
    apart=[far(h,s) for _,h,s in rows] or [0]
    full=[r for r in csv.DictReader(lines[first:]) if r.get("casts")]
    # the n-th cast shown answers the n-th click, also when it came after the next one
    clicked=[]; showed=[]
    for a,b in zip(full,full[1:]):
        if a["right"]=="0" and b["right"]=="1": clicked.append(float(b["ms"]))
        showed+=[float(b["ms"])]*(int(b["casts"])-int(a["casts"]))
    waits=[b-a for a,b in zip(clicked,showed)]
    presses=len(clicked)
    leaps=[]; watched=0
    places=lambda row: {m.split(":")[0]:tuple(map(float,m.split(":")[1:])) for m in (row["monsters"] or "").split("|") if m}
    before=places(full[0]) if full else {}
    for a,b in zip(full,full[1:]):
        now=places(b); span=float(b["ms"])-float(a["ms"])
        if span<100 and far((float(a["hero_x"]),float(a["hero_y"])),(float(b["hero_x"]),float(b["hero_y"])))<3:
            for k in now.keys()&before.keys():
                watched+=span
                if (d:=far(now[k],before[k]))>3: leaps.append(d)
        before=now
    moves={}
    for kind,a,b in re.findall(r"move: trace \d+ (0x15|0x96|0x16/0x0D): server \([^)]*\) drawn \[([\d., -]+)\] -> \[([\d., -]+)\]",text): moves.setdefault(kind,[]).append(far(number(a),number(b)))
    resets,checks=moves.get("0x15",[]),moves.get("0x96",[])
    pings=[int(x) for x in re.findall(r"move: ping \d+ round trip (\d+) ms",text)]
    middle=lambda v: st.median(v) if v else 0
    report.append(f"{lag:>12}  ping {middle(pings):4.0f}  frames {len(rows):5}  moved {sum(d for d,_ in steps):6.0f}  jumps {len(jumps):3} (max {max(jumps,default=0):5.1f})  speed {run:4.1f}, too fast {hurried:4.1f}% of the time  "
        f"resets {len(resets):3} (median {middle(resets):4.1f}, max {max(resets,default=0):5.1f})  checks {len(checks):3} (max {max(checks,default=0):4.1f})  off course {middle(off):3.1f} (worst {max(off,default=0):4.1f}, over 3: {sum(d>3 for d in off)} of {len(off)})  casts {len(waits)} of {presses} ({middle(waits):.0f} ms, max {max(waits,default=0):.0f})  monsters {len(leaps)/max(watched/60000,1/60):.1f} jumps a minute (max {max(leaps,default=0):.1f}, {watched/60000:.1f} min)  lost {(re.findall(r'losses (.*)',out) or ['?'])[0].strip()}  apart {middle(apart):4.1f} (max {max(apart):5.1f})")
    print(report[-1],flush=True)
(W/"run/lag-report.txt").write_text("\n".join(report)+"\n")
