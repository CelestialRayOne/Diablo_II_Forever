"""Runs a command when it is its turn: at most SLOTS at once, first come first served, and only with memory to spare."""
import ctypes, msvcrt, os, pathlib, subprocess, sys, time
SLOTS = int(os.environ.get("BUILD_SLOTS", "5")); FREE_GB = 3.5; APART_S = 15
home = pathlib.Path(__file__).resolve().parent.parent / "run/build-slots"
queue = home / "queue"; queue.mkdir(parents=True, exist_ok=True)

class Memory(ctypes.Structure):
    _fields_ = [("size", ctypes.c_uint32), ("load", ctypes.c_uint32)] + [(n, ctypes.c_uint64) for n in "total free a b c d e".split()]

def free_gb():
    m = Memory(); m.size = ctypes.sizeof(m); ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(m)); return m.free / 2**30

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
    if free_gb() < FREE_GB or (started.exists() and time.time() - started.stat().st_mtime < APART_S): return None
    for n in reversed(range(SLOTS)):
        if held := lock(home / str(n)): started.write_text(""); return held

ticket = queue / f"{time.time_ns()}-{os.getpid()}"
waiting = lock(ticket); held = None
while not held:
    held = slot() if first(ticket) else None
    if not held: time.sleep(2)
waiting.close(); ticket.unlink(missing_ok=True)
sys.exit(subprocess.call(sys.argv[1:]))
