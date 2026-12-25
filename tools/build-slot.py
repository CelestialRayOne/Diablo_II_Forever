"""Runs a command once one of the build slots is free, so parallel builds do not run out of memory."""
import ctypes, msvcrt, os, pathlib, subprocess, sys, time
SLOTS = int(os.environ.get("BUILD_SLOTS", "3"))
class Memory(ctypes.Structure):
    _fields_ = [("size", ctypes.c_uint32), ("load", ctypes.c_uint32)] + [(n, ctypes.c_uint64) for n in "total free a b c d e".split()]
def free_gb():
    m = Memory(); m.size = ctypes.sizeof(m); ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(m)); return m.free / 2**30
home = pathlib.Path(__file__).resolve().parent.parent / "run/build-slots"
home.mkdir(parents=True, exist_ok=True)
while True:
    for n in range(SLOTS):
        slot = open(home / str(n), "a+")
        try:
            slot.seek(0); msvcrt.locking(slot.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            slot.close(); continue
        waited = 0
        while free_gb() < 2.5 and waited < 600: time.sleep(5); waited += 5
        sys.exit(subprocess.call(sys.argv[1:]))
    time.sleep(2)
