"""Read the last committed non-quad camera JPEG from the running flight service."""
import base64
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys

MAX_IMAGE = 4 * 1024 * 1024


def main_pid():
    out = subprocess.check_output(
        ["systemctl", "show", "basir-hil.service", "-p", "MainPID", "-p", "ActiveState"],
        timeout=2, universal_newlines=True)
    fields = dict(line.split("=", 1) for line in out.splitlines() if "=" in line)
    if fields.get("ActiveState") == "active":
        return int(fields["MainPID"])
    return 0


def workers(pid):
    # A launcher can either exec BASIR or keep it as a child.
    todo = [pid] if pid > 0 else []
    seen = set()
    while todo and len(seen) < 32:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        proc = Path("/proc") / str(pid)
        yield proc
        try:
            todo.extend(map(int, (proc / "task" / str(pid) / "children").read_text().split()))
        except FileNotFoundError:
            pass


def active_index(root, flight):
    for proc in workers(root):
        try:
            args = (proc / "cmdline").read_bytes().split(b"\0")
            if len(args) < 2 or Path(os.fsdecode(args[0])).name != "basir":
                continue
            if (proc / "cwd" / os.fsdecode(args[1])).resolve() != flight:
                continue
            for fd in (proc / "fd").iterdir():
                try:
                    dest = Path(os.readlink(str(fd)))
                except FileNotFoundError:
                    continue
                if dest.name == "frames_log.tsv" and fd.samefile(dest):
                    return proc, fd, dest
        except FileNotFoundError:
            continue


def read_frame(fd, index, source, previous):
    with fd.open("rb") as log:
        end = log.seek(0, os.SEEK_END)
        offset = max(0, end - 8192)
        log.seek(offset)
        # Ignore a partially flushed row. The last column names the saved image.
        rows = log.read(end - offset).split(b"\n")
        if len(rows) < 2:
            return None
        name = rows[-2].rsplit(b"\t", 1)[-1]
        if not re.fullmatch(rb"frame_[0-9]+\.jpg", name):
            return None
        cursor = "%s:%d:%s" % (source, end - len(rows[-1]), name.decode())
        result = {"source": source, "cursor": cursor, "jpeg": None}
        # First sample is a baseline. A frozen previous run must never look live.
        if previous == cursor or not previous.startswith(source + ":"):
            return result
        path = index.parent / "frames" / name.decode()
        with os.fdopen(os.open(str(path), os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as image:
            info = os.fstat(image.fileno())
            if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= MAX_IMAGE:
                return None
            data = image.read(MAX_IMAGE + 1)
        if len(data) != info.st_size or not data.startswith(b"\xff\xd8") or not data.endswith(b"\xff\xd9"):
            return None
        result["jpeg"] = base64.b64encode(data).decode("ascii")
        return result


def sample(flight, previous):
    root = main_pid()
    opened = active_index(root, flight)
    if not opened:
        return None
    proc, fd, index = opened
    start = (proc / "stat").read_text().rsplit(")", 1)[1].split()[19]
    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip()
    info = fd.stat()
    source = "%s-%s-%s-%s-%s" % (boot, proc.name, start, info.st_dev, info.st_ino)
    result = read_frame(fd, index, source, previous)
    if main_pid() == root and fd.samefile(index) and fd.stat().st_ino == info.st_ino:
        return result


if __name__ == "__main__":
    try:
        value = sample(Path(sys.argv[1]).resolve(), sys.argv[2])
    except (OSError, ValueError, subprocess.SubprocessError):
        value = None
    print(json.dumps(value))
