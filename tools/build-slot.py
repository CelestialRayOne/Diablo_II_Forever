"""Runs a command once one of the build slots is free, so parallel builds do not run out of memory."""
import msvcrt, os, pathlib, subprocess, sys, time
SLOTS = int(os.environ.get("BUILD_SLOTS", "4"))
home = pathlib.Path(__file__).resolve().parent.parent / "run/build-slots"
home.mkdir(parents=True, exist_ok=True)
while True:
    for n in range(SLOTS):
        slot = open(home / str(n), "a+")
        try:
            slot.seek(0); msvcrt.locking(slot.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError:
            slot.close(); continue
        sys.exit(subprocess.call(sys.argv[1:]))
    time.sleep(2)
