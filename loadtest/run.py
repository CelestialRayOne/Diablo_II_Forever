"""Start a loopback 3.4 realm, put scripted players in it and measure the game server.

  python run.py prepare PLAYERS
  python run.py idle|fight GAMES PER_GAME SECONDS

Only starts and stops its own processes. Reads D2R, never writes to it. LOADTEST_MODS=<folder> plays with its mods.
A run ends early, and says so, when the machine has less than 9 GB of free memory (page file included) or its CPU
stays above 90 percent. LOADTEST_CUT=<at>,<for> breaks every player's connection <at> seconds after it began and
refuses new ones for <for> seconds; "returns" counts the players who came back. The programs come from engine/target; LOADTEST_RUN is where the characters and logs go.
"""
import ctypes as C
import json
import os
import shutil
import socket
import subprocess
import sys
import threading
import time
from ctypes import wintypes as W

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
D2R = os.environ.get("LOADTEST_D2R", r"F:\Diablo II Resurrected")
RUN = os.environ.get("LOADTEST_RUN", os.path.join(ROOT, "run", "load"))
MODS = os.environ.get("LOADTEST_MODS")
MOD_ARGS = ["--mods-dir", MODS] if MODS else []
if MODS:
    os.environ["LOADTEST_ESR"] = "1"
MIN_FREE_GB, MAX_CPU, BUSY_SECONDS = 9, 90, 5


def program(repo, name):
    built = os.path.join(ROOT, "engine", "target", repo)
    places = [os.path.join(built, *way, "release", name + ".exe") for way in ([], ["x86_64-pc-windows-msvc"])]
    return next((place for place in places if os.path.exists(place)), places[-1])


SERVER, GATEWAY, BOT = program("d2-server", "d2-server"), program("d2-gateway", "d2-gateway"), program("loadtest", "loadtest")
BASE_DB = os.path.join(RUN, "players.redb")
BELOW_NORMAL = 0x4000

k32 = C.WinDLL("kernel32", use_last_error=True)
psapi = C.WinDLL("psapi")


class Mem(C.Structure):
    _fields_ = [("cb", W.DWORD), ("faults", W.DWORD)] + [
        (n, C.c_size_t) for n in ("peak_ws", "ws", "a", "b", "c", "d", "pagefile", "peak_pagefile", "private")
    ]


def usage(proc):
    h = W.HANDLE(int(proc._handle))
    m = Mem()
    m.cb = C.sizeof(m)
    psapi.GetProcessMemoryInfo(h, C.byref(m), m.cb)
    # GetProcessTimes samples once per clock tick and misses short bursts, so count cycles.
    n = C.c_ulonglong()
    k32.QueryProcessCycleTime(h, C.byref(n))
    return m.ws / 2**20, m.private / 2**20, n.value / cycles_per_second()


_HZ = []


def cycles_per_second():
    """Cycles one fully busy core is charged per second, measured on this process."""
    if not _HZ:
        k32.GetCurrentProcess.restype = W.HANDLE
        me, a, b = W.HANDLE(k32.GetCurrentProcess()), C.c_ulonglong(), C.c_ulonglong()
        t = time.perf_counter()
        k32.QueryProcessCycleTime(me, C.byref(a))
        while time.perf_counter() - t < 0.5:
            pass
        k32.QueryProcessCycleTime(me, C.byref(b))
        _HZ.append((b.value - a.value) / (time.perf_counter() - t))
    return _HZ[0]


def system_times():
    t = [W.FILETIME() for _ in range(3)]
    k32.GetSystemTimes(*[C.byref(x) for x in t])
    idle, kernel, user = ((x.dwHighDateTime << 32 | x.dwLowDateTime) / 1e7 for x in t)
    return idle, kernel + user


class MemoryStatus(C.Structure):
    _fields_ = [("size", C.c_uint32), ("load", C.c_uint32)] + [(n, C.c_uint64) for n in "ram ram_free all all_free a b c".split()]


def free_gb():
    m = MemoryStatus()
    m.size = C.sizeof(m)
    k32.GlobalMemoryStatusEx(C.byref(m))
    return m.all_free / 2**30


class Guard:
    """Says why a run has to stop."""

    def __init__(self):
        self.last, self.busy_since, self.lowest, self.why = system_times(), None, free_gb(), None

    def check(self):
        now, free = system_times(), free_gb()
        used = 100 * (1 - (now[0] - self.last[0]) / max(1e-9, now[1] - self.last[1]))
        self.last, self.lowest = now, min(self.lowest, free)
        self.busy_since = (self.busy_since or time.time()) if used > MAX_CPU else None
        if free < MIN_FREE_GB:
            self.why = f"only {free:.1f} GB of memory left"
        elif self.busy_since and time.time() - self.busy_since > BUSY_SECONDS:
            self.why = f"the CPU stayed above {MAX_CPU} percent"
        if self.why:
            raise SystemExit("STOPPED: " + self.why)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Proc:
    def __init__(self, args, log):
        self.log = open(os.path.join(RUN, log), "w", encoding="utf8")
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                  text=True, errors="replace")
        self.lines, self.cv = [], threading.Condition()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.p.stdout:
            self.log.write(line)
            self.log.flush()
            with self.cv:
                self.lines.append(line.rstrip())
                self.cv.notify_all()
        with self.cv:
            self.lines.append(None)
            self.cv.notify_all()

    def wait_line(self, prefix, timeout=180):
        end, i = time.time() + timeout, 0
        with self.cv:
            while True:
                while i < len(self.lines):
                    line = self.lines[i]
                    if line is None:
                        raise SystemExit(f"process exited early: {self.lines[-12:-1]}")
                    if line.startswith(prefix):
                        return line[len(prefix):].split()
                    i += 1
                if time.time() > end:
                    raise SystemExit(f"timed out waiting for {prefix!r}: {self.lines[-8:]}")
                self.cv.wait(1)

    def stop(self):
        try:
            self.p.stdin.close()
            self.p.wait(40)
        except (OSError, subprocess.TimeoutExpired):
            self.p.kill()
        return self.p.returncode


def frame_times(lines):
    """Median, 99th percentile and worst of the counts the server printed in `lines`, in milliseconds."""
    out = {}
    for name in ("work", "gap"):
        counts = {}
        for line in lines:
            if line and line.startswith(f"frame times {name}"):
                for part in line.split()[3:]:
                    step, count = map(int, part.split(":"))
                    counts[step] = counts.get(step, 0) + count
        total, seen, marks = sum(counts.values()), 0, {}
        for step in sorted(counts):
            seen += counts[step]
            for label, share in (("median", .5), ("p99", .99), ("worst", 1)):
                if label not in marks and seen >= share * total:
                    marks[label] = step / 10
        out[name] = {"frames": total, **marks}
    return out


class Relay:
    """A line to the game server that breaks once."""

    def __init__(self, target, at, length):
        self.target, self.at, self.length, self.begin, self.ends = target, at, length, None, []
        self.sock = socket.create_server(("127.0.0.1", 0), backlog=600)
        self.port = self.sock.getsockname()[1]
        for work in (self.accept, self.cut):
            threading.Thread(target=work, daemon=True).start()

    def dark(self):
        return self.begin and self.at <= time.time() - self.begin < self.at + self.length

    def accept(self):
        while True:
            near = self.sock.accept()[0]
            if self.dark():
                near.close()
                continue
            far = socket.create_connection(("127.0.0.1", self.target))
            self.begin = self.begin or time.time()
            self.ends += [near, far]
            for a, b in ((near, far), (far, near)):
                a.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                threading.Thread(target=self.pump, args=(a, b), daemon=True).start()

    @staticmethod
    def pump(a, b):
        try:
            while data := a.recv(65536):
                b.sendall(data)
        except OSError:
            pass
        for end in (a, b):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def cut(self):
        while not self.dark():
            time.sleep(0.05)
        for end in self.ends:
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def start_gateway(db, game_port):
    g = Proc([GATEWAY, "--database", db, "--profile", "3.4", "--server-exe", SERVER, "--data-dir", D2R, *MOD_ARGS,
              "--store-bind", "127.0.0.1:0", "--bind", "127.0.0.1:0", "--mcp-bind", "127.0.0.1:0",
              "--game-port", str(game_port), "--realm", "Loopback", "--exit-on-input-end"], "gateway.log")
    store = g.wait_line("native store listening ")[0]
    bncs = g.wait_line("gateway listening ")[0]
    return g, store, bncs


def main():
    os.makedirs(RUN, exist_ok=True)
    if sys.argv[1] == "prepare":
        gw, _, bncs = start_gateway(BASE_DB, free_port())
        t = time.time()
        r = subprocess.run([BOT, "prepare", bncs, sys.argv[2], "1", "0", "p"], capture_output=True, text=True)
        print(r.stdout.strip(), r.stderr[-600:], f"{time.time() - t:.1f}s, gateway exit {gw.stop()}")
        return
    mode, games, per, secs = sys.argv[1], *map(int, sys.argv[2:5])
    db = os.path.join(RUN, "run.redb")
    shutil.copyfile(BASE_DB, db)
    port = free_port()
    gw, store, bncs = start_gateway(db, port)
    srv = bot = None
    try:
        time.sleep(5)  # the gateway's helper reads its tables first; both at once is a needless peak
        t = time.time()
        os.environ["D2_FRAME_TIMES"] = "1"
        guard = Guard()
        srv = Proc([SERVER, "serve-realm", "--d2r", "--data-dir", D2R, *MOD_ARGS, "--listen", f"127.0.0.1:{port}",
                    "--store", store, "--gsid", str(int(time.time()) & 0x3FFFFFFF | 1), "--game-id", "1",
                    "--seats", "8", "--game-slots", str(games), "--game-count", "0", "--game-seed", "3",
                    "--live-world", "--write-saves", "--exit-on-input-end"], "server.log")
        srv.wait_line("listening on ")
        load_s = time.time() - t
        time.sleep(1)
        base_ws, base_priv, _ = usage(srv.p)
        if cut := os.environ.get("LOADTEST_CUT"):
            os.environ["LOADTEST_RELAY"] = str(Relay(port, *map(float, cut.split(","))).port)
        bot = subprocess.Popen([BOT, mode, bncs, str(games * per), str(per), str(secs), format(int(time.time()) % 9999, "d")],
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                               env={**os.environ, "LOADTEST_GAME_PORT": str(port)})
        line = []
        reader = threading.Thread(target=lambda: line.append(bot.stdout.readline()), daemon=True)
        reader.start()
        while reader.is_alive():
            reader.join(1)
            guard.check()
        start = line[0].split()
        if start[:1] != ["START"]:
            raise SystemExit(f"bots failed: {start} {bot.communicate()[1][-900:]}")
        t0 = time.time()
        while time.time() < t0 + secs * 0.55:
            time.sleep(1)
            guard.check()
        first_line = len(srv.lines)
        c0, s0, w0 = usage(srv.p)[2], system_times(), time.time()
        peak_ws = peak_priv = 0
        while time.time() < t0 + secs - 1:
            time.sleep(1)
            guard.check()
            ws, priv, _ = usage(srv.p)
            peak_ws, peak_priv = max(peak_ws, ws), max(peak_priv, priv)
        c1, s1, w1 = usage(srv.p)[2], system_times(), time.time()
        frames = frame_times(srv.lines[first_line:])
        out, err = bot.communicate(timeout=90)
        seen = json.loads(out.strip().splitlines()[-1]) if out.strip() else {"error": err[-800:]}
        if err.strip():
            print("trace:\n" + err[-7000:])
        if seen.get("joined") != games * per or seen.get("errors"):
            print("INVALID RUN: not every player joined and finished")
        cores = (c1 - c0) / (w1 - w0)
        print(json.dumps({
            "character_lookup_ms": float(start[1]), "mode": mode, "games": games, "players": games * per, "load_seconds": round(load_s, 1),
            "base_private_mb": round(base_priv), "peak_private_mb": round(peak_priv), "peak_ws_mb": round(peak_ws),
            "private_mb_per_game": round((peak_priv - base_priv) / games, 1),
            "ghz_measured": round(cycles_per_second() / 1e9, 2),
            "server_cores": round(cores, 3),
            "cpu_ms_per_game_frame": round(cores * 1000 / 25 / games, 3),
            "frame_ms": frames["work"], "frame_gap_ms": frames["gap"], "lowest_free_gb": round(guard.lowest, 1),
            "private_mb_per_player": round((peak_priv - base_priv) / games / per, 2),
            "pc_cpu_percent": round(100 * (1 - (s1[0] - s0[0]) / (s1[1] - s0[1]))),
            "kb_s_per_player": round(seen.get("bytes", 0) / 1024 / secs / (games * per), 2),
            "bots": seen}, indent=1))
    finally:
        if bot and bot.poll() is None:
            bot.kill()
        codes = (srv.stop() if srv else None, gw.stop())
        print("exit codes server, gateway:", codes)


main()
