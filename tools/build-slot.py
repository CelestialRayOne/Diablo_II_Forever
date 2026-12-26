"""Runs a command when it is its turn: a few at once, first come first served, and only while the machine has CPU and memory to spare.
QUEUE=<name> uses a queue of its own (the game client: one at a time; running tests: three). A command is stopped before memory runs out."""
import ctypes, msvcrt, os, pathlib, subprocess, sys, time
NAME = os.environ.get("QUEUE", "")
SLOTS = int(os.environ.get("BUILD_SLOTS", "1" if NAME else "2"))
BUSY = float(os.environ.get("BUSY_PERCENT", "90")); NEED_GB = 9; APART_S = 20
STOP_GB = float(os.environ.get("STOP_GB", "2"))  # free memory, page file included
home = pathlib.Path(__file__).resolve().parent.parent / "run" / ("build-slots" + (f"-{NAME}" if NAME else ""))
queue = home / "queue"; queue.mkdir(parents=True, exist_ok=True)
kernel = ctypes.windll.kernel32

class Memory(ctypes.Structure):
    _fields_ = [("size", ctypes.c_uint32), ("load", ctypes.c_uint32)] + [(n, ctypes.c_uint64) for n in "ram ram_free all all_free c d e".split()]

def memory():
    m = Memory(); m.size = ctypes.sizeof(m); kernel.GlobalMemoryStatusEx(ctypes.byref(m)); return m

def cpu_percent(seconds=1):
    def now():
        t = [ctypes.c_uint64() for _ in range(3)]; kernel.GetSystemTimes(*map(ctypes.byref, t))
        return t[0].value, t[1].value + t[2].value  # idle, all
    a = now(); time.sleep(seconds); b = now()
    return 100 * (1 - (b[0] - a[0]) / max(1, b[1] - a[1]))

def spare():
    m = memory()
    return m.load <= BUSY and 100 * (1 - m.all_free / m.all) <= BUSY and m.all_free >= NEED_GB * 2**30 and cpu_percent() <= BUSY

def lock(path):
    """The open file while this process holds it, else None. The lock ends with the process."""
    f = open(path, "a+")
    try:
        f.seek(0); msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1); return f
    except OSError:
        f.close()

def first(mine):
    for other in sorted(queue.iterdir()):
        if other == mine: return True
        try: other.unlink()  # a waiting process keeps its ticket open
        except OSError: return False
    return True

def slot():
    started = home / "started"
    if started.exists() and time.time() - started.stat().st_mtime < APART_S and not NAME: return None
    for n in range(SLOTS):
        if held := lock(home / str(n)):
            if spare(): started.write_text(""); return n, held
            held.close(); return None

ticket = queue / f"{time.time_ns()}-{os.getpid()}"
waiting = lock(ticket); held = None
while not held:
    held = slot() if first(ticket) else None
    if not held: time.sleep(2)
waiting.close(); ticket.unlink(missing_ok=True)
child = subprocess.Popen(sys.argv[1:])
while True:
    try: sys.exit(child.wait(1))
    except subprocess.TimeoutExpired: pass
    # The second slot gives way first, so one build can finish.
    if memory().all_free < STOP_GB * 2**30 * (1 + held[0] * 0.5):
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(child.pid)], capture_output=True)
        child.wait(); sys.exit("build-slot: stopped, the machine was running out of memory; run it again")
