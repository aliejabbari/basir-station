#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
BASIR Station ground feed: follows the running BASIR's run folder and passes its new rows on.

The station pipes this file into `python3 -I -B -u - [options]` over SSH and reads its stdout while the
ground-control page is open; closing the page closes the channel, the next write fails and the script
exits (within a second: it writes a heartbeat every second). Read-only: it opens files for reading and
lists /proc, nothing else.

  * The run folder comes from the BASIR process itself: the TSV files it holds open (the results TSV,
    <name>_classical.tsv, basir_tx_sent.tsv, basir_poori_tx.tsv) and its log. When BASIR restarts, the
    new process has a new folder and the feed follows it; when it stops, the feed says so and waits.
  * Each file is read from its end: its header, the last --backfill rows (marked, for the trail), then
    every complete line as it is written. A partial last line waits for its newline. A truncated or
    replaced file starts again from its header.
  * Nothing is parsed: the station reads the columns by the header.

Output: one JSON object per line (see station-core/src/ground/feed.rs).
Options:
  --interval S   poll period (default 0.1 s)
  --backfill N   old rows sent per file when it is first read (default 400)
  --root DIR     read the filesystem under DIR (tests)
  --max-seconds S  exit after S seconds (tests)
Python 3.6 or newer, standard library only.
"""

import argparse
import json
import os
import re
import sys
import time

FEED_VERSION = 1
ROOT = ""
SIDE = ("_ground_speed.tsv", ".inputs.tsv", ".attempts.tsv", "frames_log.tsv", "smart_crop_diagnostics.tsv")
LOG_KEEP = re.compile(r"/ERR\]|/WRN\]|[Cc]amera (start|recover|restart)|unpaired|idle…|waiting MOHAJER|Poori HIL|Serial HIL: |TX scheduler|Fatal")
MAX_READ = 2 << 20          # bytes read from one file per poll
MAX_LINE = 64 << 10         # a longer "line" is no TSV row


def P(path):
    return ROOT + path if ROOT and path.startswith("/") else path


def readlink(path):
    try:
        return os.readlink(P(path))
    except OSError:
        return None


def read_text(path, limit=1 << 16):
    try:
        with open(P(path), "rb") as fh:
            return fh.read(limit).decode("utf-8", "replace")
    except OSError:
        return None


def listdir(path):
    try:
        return os.listdir(P(path))
    except OSError:
        return []


def out(msg):
    """One message; a closed channel ends the feed."""
    try:
        sys.stdout.write(json.dumps(msg, separators=(",", ":"), ensure_ascii=False) + "\n")
        sys.stdout.flush()
    except (BrokenPipeError, OSError, ValueError):
        os._exit(0)


# ─────────────────────────────── the BASIR process ───────────────────────────────

def proc_start(pid):
    """The process's start time in clock ticks since boot (orders processes by age), or None."""
    s = read_text("/proc/%d/stat" % pid, 4096)
    if not s:
        return None
    rest = s[s.rfind(")") + 2:].split()
    if len(rest) < 20 or rest[0] == "Z":
        return None
    try:
        return int(rest[19])
    except ValueError:
        return None


def find_basir():
    """The newest running BASIR process: comm `basir` (the binary every build installs)."""
    best = None
    for e in listdir("/proc"):
        if not e.isdigit():
            continue
        pid = int(e)
        comm = (read_text("/proc/%d/comm" % pid, 64) or "").strip()
        if comm != "basir":
            continue
        st = proc_start(pid)
        if st is None:
            continue
        if best is None or st > best[1]:
            best = (pid, st)
    return best[0] if best else None


def alive(pid):
    if not pid:
        return False
    comm = (read_text("/proc/%d/comm" % pid, 64) or "").strip()
    return comm == "basir" and proc_start(pid) is not None


def kind_of(path):
    n = os.path.basename(path)
    if n.endswith("_classical.tsv"):
        return "classical"
    if n.endswith("poori_tx.tsv"):
        return "poori_tx"
    if n.endswith("tx_sent.tsv"):
        return "tx_sent"
    if n.endswith(".tsv") and not n.endswith(SIDE):
        return "main"
    if n.endswith(".log"):
        return "log"
    return None


def run_files(pid):
    """The run's files from the process's open files: {kind: path}, the run folder, the config."""
    found = {}
    for fd in listdir("/proc/%d/fd" % pid):
        t = readlink("/proc/%d/fd/%s" % (pid, fd))
        if not t or not t.startswith("/") or t.endswith(" (deleted)"):
            continue
        k = kind_of(t)
        if not k:
            continue
        found.setdefault(k, []).append((t, fd))
    files = {}
    for k, v in found.items():
        if k == "main":
            files[k] = sorted(v, key=lambda x: (len(os.path.basename(x[0])), x[0]))[0][0]
        elif k == "log":
            # the run's own log (basir.log in the run folder) over the service's stdout log
            own = [x for x in v if os.path.basename(x[0]) == "basir.log"]
            files[k] = (own or sorted(v, key=lambda x: int(x[1]) if x[1].isdigit() else 99))[0][0]
        else:
            files[k] = sorted(v)[0][0]
    anchor = files.get("main") or files.get("log")
    run_dir = os.path.dirname(anchor) if anchor else None
    cfg_path = None
    if run_dir and os.path.isfile(P(run_dir + "/config_used.cfg")):
        cfg_path = run_dir + "/config_used.cfg"
    else:
        raw = read_text("/proc/%d/cmdline" % pid, 8192) or ""
        args = [a for a in raw.split("\0") if a]
        cwd = readlink("/proc/%d/cwd" % pid) or "/"
        for a in args[1:]:
            if a.startswith("-"):
                continue
            p = a if a.startswith("/") else os.path.normpath(os.path.join(cwd, a))
            if p.endswith(".cfg") and os.path.isfile(P(p)):
                cfg_path = p
            break
    return files, run_dir, cfg_path


# ─────────────────────────────── tailing ───────────────────────────────

class Tail(object):
    """One growing file read from its end, line by line."""

    def __init__(self, kind, path, backfill):
        self.kind, self.path, self.backfill = kind, path, backfill
        self.fh = None
        self.ino = None
        self.pos = 0
        self.buf = b""
        self.header_done = kind == "log"

    def close(self):
        if self.fh:
            try:
                self.fh.close()
            except OSError:
                pass
        self.fh = None

    def _open(self):
        try:
            self.fh = open(P(self.path), "rb")
            st = os.fstat(self.fh.fileno())
        except OSError:
            self.fh = None
            return False
        self.ino = st.st_ino
        self.pos = 0
        self.buf = b""
        return True

    def _lines(self, data):
        data = self.buf + data
        parts = data.split(b"\n")
        self.buf = parts.pop()
        if len(self.buf) > MAX_LINE:
            self.buf = b""
        res = []
        for p in parts:
            if len(p) > MAX_LINE:
                continue
            if p.endswith(b"\r"):
                p = p[:-1]
            res.append(p.decode("utf-8", "replace"))
        return res

    def poll(self, emit):
        """Read what is new; returns False when the file is gone."""
        try:
            st = os.stat(P(self.path))
        except OSError:
            self.close()
            return False
        if self.fh is not None and (st.st_ino != self.ino or st.st_size < self.pos):
            # replaced or truncated: from its header again
            self.close()
            emit({"t": "reset", "f": self.kind})
            self.header_done = self.kind == "log"
        if self.fh is None:
            if not self._open():
                return False
            if not self.header_done:
                head = self.fh.read(1 << 16)
                nl = head.find(b"\n")
                if nl < 0:
                    # no complete header yet: try again next poll
                    self.close()
                    return True
                emit({"t": "hdr", "f": self.kind, "line": head[:nl].rstrip(b"\r").decode("utf-8", "replace")})
                self.header_done = True
                start = nl + 1
            else:
                start = 0
            size = st.st_size
            back = max(start, size - self.backfill * 900) if self.backfill > 0 else size
            if self.kind == "log":
                back = max(start, size - 32768)
            self.fh.seek(back)
            if back > start:
                self.fh.readline()            # into the next whole line
            self.pos = self.fh.tell()
            data = self.fh.read(max(0, size - self.pos))
            self.pos += len(data)
            lines = self._lines(data)
            if self.kind == "log":
                lines = [l for l in lines if LOG_KEEP.search(l)][-6:]
            elif self.backfill > 0:
                lines = lines[-self.backfill:]
            else:
                lines = []
            if lines:
                emit({"t": "log", "lines": lines} if self.kind == "log" else
                     {"t": "rows", "f": self.kind, "lines": lines, "bf": True, "mtime": st.st_mtime})
            return True
        if st.st_size > self.pos:
            self.fh.seek(self.pos)
            data = self.fh.read(min(st.st_size - self.pos, MAX_READ))
            self.pos += len(data)
            lines = self._lines(data)
            if self.kind == "log":
                lines = [l for l in lines if LOG_KEEP.search(l)][-3:]
                if lines:
                    emit({"t": "log", "lines": lines})
            elif lines:
                emit({"t": "rows", "f": self.kind, "lines": lines})
        return True


class Feed(object):
    def __init__(self, backfill):
        self.backfill = backfill
        self.pid = None
        self.run_dir = None
        self.files = {}
        self.tails = {}
        self.last_run_msg = None
        self.gone_sent = False
        self.warned_pid = None

    def discover(self):
        pid = self.pid if alive(self.pid) else find_basir()
        if not pid:
            if self.pid and not self.gone_sent:
                out({"t": "gone"})
                self.gone_sent = True
            self.pid = None
            return
        files, run_dir, cfg_path = run_files(pid)
        if not files:
            if pid != self.warned_pid:
                self.warned_pid = pid
                if not os.access(P("/proc/%d/fd" % pid), os.R_OK):
                    out({"t": "err", "msg": "BASIR (pid %d) runs as another user: its files cannot be followed" % pid})
                else:
                    out({"t": "err", "msg": "BASIR (pid %d) has no results file open yet" % pid})
            self.pid = pid
            return
        changed = pid != self.pid or run_dir != self.run_dir or files != self.files
        self.pid = pid
        self.gone_sent = False
        if not changed:
            return
        if run_dir != self.run_dir:
            for t in self.tails.values():
                t.close()
            self.tails = {}
        self.run_dir, self.files = run_dir, files
        cfg = read_text(cfg_path, 256 << 10) if cfg_path else None
        out({"t": "run", "dir": run_dir, "pid": pid, "alive": True, "files": files, "cfg": cfg, "cfg_path": cfg_path})
        for k, p in files.items():
            if k not in self.tails or self.tails[k].path != p:
                if k in self.tails:
                    self.tails[k].close()
                self.tails[k] = Tail(k, p, 0 if k == "log" else self.backfill)

    def poll(self):
        for k in sorted(self.tails):
            try:
                self.tails[k].poll(out)
            except (OSError, ValueError) as e:
                out({"t": "err", "msg": "%s: %s" % (k, e)})


def main(argv=None):
    global ROOT
    ap = argparse.ArgumentParser()
    ap.add_argument("--interval", type=float, default=0.1)
    ap.add_argument("--backfill", type=int, default=400)
    ap.add_argument("--root", default="")
    ap.add_argument("--max-seconds", type=float, default=0.0)
    a = ap.parse_args(argv)
    ROOT = a.root.rstrip("/")
    interval = min(max(a.interval, 0.02), 2.0)
    out({"t": "hello", "v": FEED_VERSION, "now": time.time(), "py": "%d.%d" % sys.version_info[:2]})
    f = Feed(max(0, a.backfill))
    t_start = time.time()
    next_disc = 0.0
    next_hb = 0.0
    parent = os.getppid()
    while True:
        now = time.time()
        if now >= next_disc:
            f.discover()
            next_disc = now + 1.0
        f.poll()
        if now >= next_hb:
            out({"t": "hb", "now": now, "alive": bool(f.pid)})
            next_hb = now + 1.0
            # the SSH session that started us is gone
            if os.getppid() != parent:
                return 0
        if a.max_seconds and now - t_start >= a.max_seconds:
            return 0
        time.sleep(interval)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(0)
