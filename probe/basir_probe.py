#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
BASIR Station probe: a read-only snapshot of one BASIR Jetson, printed as one JSON document.

The station pipes this file into `python3 -I -B - [options]` over SSH, so nothing is
installed on the board and nothing on it is written. The script opens files for reading,
lists directories and asks systemctl, ip and ldd questions; it never opens a device.
Each section answers on its own: a section that fails is named in "errors" and the
others still report.

Sections (--sections, comma separated; default identity,health,services,processes):
  identity   which board this is: serial, model, L4T, software, clock, network
  health     load, memory, temperatures, GPU, power mode and rails, fan, disks
  services   the BASIR systemd units and what they point at
  processes  BASIR-related processes and the devices they hold open
  builds     every Basir_HIL* directory: commit, binaries, flags, run script, configs
  data       models, engines, map tiles, DEM and dataset the active configs use
  devices    serial ports, cameras and USB devices
  runs       recordings: run folders under every run_archive_root the configs name, and logger sessions
  runtime    what the running BASIR says it is doing (MOHAJER packets, loaded config, errors), from its log
  hil_datasets  every dataset a serial-HIL config can replay (a frame table and its images), with the maps
             and DEMs under each one's track
Options:
  --deep              hash binaries and engines, read binary markers, run ldd
  --config PATH       the full text and parsed keys of one config (repeatable)
  --analyze-run DIR   what a recording holds and whether it flew (repeatable)
  --coverage DIR      map tiles and DEM under a recording's track (with --tiles-root and --dem-path); DIR may
                      also be a recording's frame table itself (a HIL config's data.file)
  --log PATH          the tail of a log file (repeatable); --log-lines N (default 200)
  --file PATH         the full text (up to 1 MB), md5, mode and owner of a small file (repeatable)
  --stat PATH         whether a path is on the board: a file (its size) or a folder (its entries) (repeatable)
  --hil-dataset PATH  hil_datasets looks at this frame table only (repeatable)
  --root DIR          read the filesystem under DIR (tests); commands from DIR/_cmd/*.txt
  --selftest          run the parser tests and exit
Python 3.6 or newer (JetPack 4 to 7), standard library only.
"""

import argparse
import glob
import hashlib
import json
import math
import os
import re
import socket
import stat
import subprocess
import sys
import time

PROBE_VERSION = "1.2.0"
SCHEMA = 1

ROOT = ""            # --root, for tests
DEEP = False         # --deep
DEADLINE = None      # monotonic time after which slow loops stop and say so


# ─────────────────────────── filesystem, read-only ───────────────────────────

def P(path):
    """Board path -> the path to open (under --root in tests)."""
    return ROOT + path if ROOT and path.startswith("/") else path


def unP(path):
    if ROOT and path.startswith(ROOT):
        return path[len(ROOT):] or "/"
    return path


def read_bytes(path, limit=1 << 20):
    try:
        with open(P(path), "rb") as fh:
            return fh.read(limit)
    except (OSError, ValueError):
        return None


def read_text(path, limit=1 << 20):
    b = read_bytes(path, limit)
    return None if b is None else b.decode("utf-8", "replace")


def read_line(path):
    t = read_text(path, 4096)
    if t is None:
        return None
    return t.replace("\x00", "").strip()


def read_num(path, conv=int):
    t = read_line(path)
    if not t:
        return None
    try:
        return conv(t.split()[0])
    except ValueError:
        return None


def listdir(path):
    try:
        return sorted(os.listdir(P(path)))
    except OSError:
        return []


def isdir(path):
    return os.path.isdir(P(path))


def isfile(path):
    return os.path.isfile(P(path))


def islink(path):
    return os.path.islink(P(path))


def exists(path):
    return os.path.exists(P(path))


def readlink(path):
    try:
        return os.readlink(P(path))
    except OSError:
        return None


def realpath(path):
    return unP(os.path.realpath(P(path)))


def st(path, follow=True):
    try:
        s = os.stat(P(path)) if follow else os.lstat(P(path))
    except OSError:
        return None
    return {"size": s.st_size, "mtime": int(s.st_mtime), "mode": s.st_mode, "uid": s.st_uid}


def globp(pattern):
    return sorted(unP(p) for p in glob.glob(P(pattern)))


def count_entries(path, cap=500000):
    """Entries in a directory, counted without building a list; capped."""
    n = 0
    try:
        with os.scandir(P(path)) as it:
            for _ in it:
                n += 1
                if n >= cap:
                    break
    except OSError:
        return None
    return n


def time_left():
    return DEADLINE is None or time.monotonic() < DEADLINE


def file_hash(path, algo="sha256", limit=None):
    h = hashlib.new(algo)
    done = 0
    try:
        with open(P(path), "rb") as fh:
            while True:
                chunk = fh.read(1 << 20)
                if not chunk:
                    break
                h.update(chunk)
                done += len(chunk)
                if limit and done >= limit:
                    return None
    except OSError:
        return None
    return h.hexdigest()


def tail_lines(path, n=200, max_bytes=1 << 20):
    """The last n lines of a text file, read from its end."""
    try:
        with open(P(path), "rb") as fh:
            fh.seek(0, os.SEEK_END)
            size = fh.tell()
            want = min(size, max_bytes)
            pos, buf = size, b""
            while pos > size - want and buf.count(b"\n") <= n:
                step = min(65536, pos - (size - want))
                pos -= step
                fh.seek(pos)
                buf = fh.read(step) + buf
    except OSError:
        return None
    lines = buf.replace(b"\x00", b"").decode("utf-8", "replace").splitlines()
    return {"path": path, "size": size, "lines": lines[-n:]}


def run(name, argv, timeout=3.0, env=None):
    """(exit code, stdout) of a read-only command; (None, '') if it cannot run."""
    if ROOT:
        t = read_text("/_cmd/%s.txt" % name)
        return (0, t) if t is not None else (None, "")
    try:
        p = subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                           stdin=subprocess.DEVNULL, timeout=timeout, env=env)
        return p.returncode, p.stdout.decode("utf-8", "replace")
    except (OSError, subprocess.SubprocessError):
        return None, ""


# ─────────────────────────────── parsers ──────────────────────────────────

def parse_l4t(text):
    """'# R36 (release), REVISION: 4.3, GCID: ...' -> '36.4.3'."""
    if not text:
        return None
    m = re.search(r"R(\d+)\s*\(release\),\s*REVISION:\s*([0-9.]+)", text)
    return "%s.%s" % (m.group(1), m.group(2).rstrip(".")) if m else None


def parse_cfg(text):
    """
    A BASIR .cfg exactly as src/config.cpp reads it: trimmed lines, '#' or ';' lines
    skipped, [section] headers, key = value, an inline comment cut at the first '#' or
    ';' anywhere in the value, and the last assignment of a key wins.
    Returns (kv, duplicates, sections in order).
    """
    kv, dups, sections, section = {}, [], [], ""
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line[0] in "#;":
            continue
        if line[0] == "[" and line[-1] == "]":
            section = line[1:-1].strip()
            if section not in sections:
                sections.append(section)
            continue
        eq = line.find("=")
        if eq < 0:
            continue
        key, val = line[:eq].strip(), line[eq + 1:].strip()
        for ch in "#;":
            pos = val.find(ch)
            if pos >= 0:
                val = val[:pos].strip()
        full = section + "." + key if section else key
        if full in kv and full not in dups:
            dups.append(full)
        kv[full] = val
    return kv, dups, sections


LABEL_RE = re.compile(r"\b([A-Z0-9]{2,}_\d{4}-\d{2}-\d{2}_[A-Z0-9]+)\b")


def cfg_label(text, name):
    """The operator label of a calibrated config (TAKI_2026-10-18_HADI1), if it has one."""
    m = LABEL_RE.search(name)
    if m:
        return m.group(1)
    for line in text.splitlines():
        if line.lstrip().startswith("#"):
            m = LABEL_RE.search(line)
            if m:
                return m.group(1)
    return None


# A board's two configs (station-core `configs.rs` has the rule): the flight config and the serial-HIL config.
FLIGHT_NAME = "serial_hil_imx_flight.cfg"
HIL_NAME = "serial_hil_dataset.cfg"
ROLE_NAMES = (FLIGHT_NAME, HIL_NAME)
ARCHIVE_DIR = ".config_archive"
HIL_MARK_RE = re.compile(r"BASIR Station: serial HIL config|basir-role:\s*serial-hil", re.I)
FLIGHT_MARK_RE = re.compile(r"basir-role:\s*flight", re.I)
MADE_FROM_RE = re.compile(r"made from ([A-Za-z0-9][A-Za-z0-9._-]*\.cfg)")


def cfg_role(text):
    """The role a config's own comments give it: `serial_hil` (BASIR Station's header of a serial-HIL config,
    or a `# basir-role: serial-hil` line), `flight` (`# basir-role: flight`), else None; and, for a serial-HIL
    config Station made, the flight config it was made from. Only the comment lines of the first 60 lines count."""
    role, made_from = None, None
    for line in text.splitlines()[:60]:
        s = line.strip()
        if not s.startswith(("#", ";")):
            continue
        if role is None and HIL_MARK_RE.search(s):
            role = "serial_hil"
            m = MADE_FROM_RE.search(s)
            made_from = m.group(1) if m else None
        elif role is None and FLIGHT_MARK_RE.search(s):
            role = "flight"
    return role, made_from


def parse_systemctl_show(text):
    """Blocks of Key=Value separated by blank lines, one per unit, in request order."""
    blocks, cur = [], {}
    for line in text.splitlines():
        if not line.strip():
            if cur:
                blocks.append(cur)
                cur = {}
            continue
        k, sep, v = line.partition("=")
        if sep:
            cur[k] = v
    if cur:
        blocks.append(cur)
    return blocks


def parse_exec(value):
    """systemd's ExecStart property -> argv of the first command."""
    m = re.search(r"argv\[\]=(.*?) ;", value or "")
    return m.group(1).split() if m else []


def parse_unit_file(text):
    """The keys of a unit file that systemctl show does not give back in usable form."""
    out = {}
    for line in (text or "").splitlines():
        s = line.strip()
        for k in ("StandardOutput", "StandardError", "ExecStart", "WorkingDirectory", "User", "Restart"):
            if s.startswith(k + "="):
                out[k] = s.split("=", 1)[1].strip()
    for k in ("StandardOutput", "StandardError"):
        v = out.get(k, "")
        m = re.match(r"^(append|file|truncate):(.+)$", v)
        if m:
            out[k + "Path"] = m.group(2)
    return out


SCRIPT_VARS = ("BASE_DIR", "MOJ_DIR", "BINARY", "CONFIG", "LOGDIR", "LOGFILE")


def parse_run_script(text, home="/home/vns"):
    """run_basir_hil.sh: the variables, the exec line, its flags and the library path."""
    raw, exec_line = {}, None
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("#"):
            continue
        m = re.match(r"^(?:export\s+)?([A-Z_][A-Z0-9_]*)=(.*)$", s)
        if m and m.group(1) in SCRIPT_VARS and m.group(1) not in raw:
            raw[m.group(1)] = m.group(2).strip()
        if s.startswith("exec ") or (exec_line is None and re.search(r"(^|/)basir(\"|\s|$)", s)
                                     and not s.startswith(("if ", "[", "echo"))):
            if s.startswith("exec ") or exec_line is None:
                exec_line = s
    res = {}

    def expand(v):
        v = v.strip()
        m = re.match(r'^"?\$\{1:-(.*)\}"?$', v)
        if m:
            v = m.group(1)
        v = v.strip('"').strip("'")
        for _ in range(3):
            for k, val in res.items():
                v = v.replace("${%s}" % k, val).replace("$%s" % k, val)
            v = v.replace("${HOME}", home).replace("$HOME", home)
        return v

    for k in SCRIPT_VARS:
        if k not in raw:
            continue
        if k == "MOJ_DIR" and "dirname" in raw[k] and "BASE_DIR" in res:
            res[k] = os.path.dirname(res["BASE_DIR"].rstrip("/"))
        else:
            res[k] = expand(raw[k])
    out = {"vars": res, "exec": exec_line}
    if exec_line:
        out["no_viz"] = "--no-viz" in exec_line
        out["quiet"] = "--quiet" in exec_line
        out["async_viz"] = "--async-viz" in exec_line
        out["mem_log"] = "--mem-log" in exec_line
        if "CONFIG" not in res:
            for tok in exec_line.split():
                if tok.strip('"').endswith(".cfg"):
                    res["CONFIG"] = expand(tok)
                    break
    m = re.search(r'export\s+LD_LIBRARY_PATH="(.*?)"', text, re.S)
    if m:
        body = m.group(1).replace("\\\n", "")
        body = re.sub(r"\$\{LD_LIBRARY_PATH[^}]*\}|\$LD_LIBRARY_PATH", "", body)
        out["ld_paths"] = [expand(p) for p in body.split(":") if p.strip()]
    return out


def parse_flags_make(text):
    """CXX_DEFINES of a CMake flags.make -> sorted -D names (with =1 dropped)."""
    out = set()
    for line in text.splitlines():
        if line.startswith(("CXX_DEFINES", "CUDA_DEFINES", "C_DEFINES")):
            for tok in line.split("=", 1)[1].split():
                if tok.startswith("-D"):
                    name = tok[2:]
                    if name.endswith("=1"):
                        name = name[:-2]
                    out.add(name)
    return sorted(out)


CMAKE_KEYS = ("CMAKE_BUILD_TYPE", "CMAKE_CUDA_STANDARD", "CMAKE_CXX_STANDARD", "OpenCV_DIR",
              "REDI_TRT_ROOT", "BASIR_ORT_ROOT", "BASIR_ENABLE_LIGHTGLUE", "BASIR_ENABLE_LOMA",
              "BASIR_ENABLE_REDI", "BASIR_ENABLE_EDM", "BASIR_ENABLE_CLASSICAL", "BASIR_ENABLE_DEM",
              "CMAKE_CXX_COMPILER", "CMAKE_CUDA_COMPILER", "CMAKE_HOME_DIRECTORY")


def parse_cmake_cache(text):
    out = {}
    for line in text.splitlines():
        m = re.match(r"^([A-Za-z0-9_]+):[A-Z]+=(.*)$", line)
        if m and m.group(1) in CMAKE_KEYS:
            out[m.group(1)] = m.group(2)
    return out


def parse_manifest(text):
    out = {}
    for line in text.splitlines():
        if ":" in line:
            k, v = line.split(":", 1)
            k = k.strip().replace(" ", "_")
            if k and len(k) < 48:
                out[k] = v.strip()
    return out


# ─────────────────────────────── identity ─────────────────────────────────

def who():
    if ROOT:
        d = dict(kv.split("=", 1) for kv in (read_line("/_cmd/id.txt") or "").split() if "=" in kv)
        return d.get("user"), d.get("home"), [g for g in d.get("groups", "").split(",") if g]
    import grp
    import pwd
    try:
        pw = pwd.getpwuid(os.getuid())
        user, home = pw.pw_name, pw.pw_dir
    except KeyError:
        user, home = str(os.getuid()), os.path.expanduser("~")
    groups = []
    for g in os.getgroups():
        try:
            groups.append(grp.getgrgid(g).gr_name)
        except KeyError:
            groups.append(str(g))
    return user, home, sorted(set(groups))


def lib_versions(names, prefix):
    out = []
    for n in names:
        if n.startswith(prefix):
            v = n[len(prefix):]
            if re.match(r"^\d+(\.[0-9a-z]+)*$", v):
                out.append(v)
    return sorted(set(out), key=lambda v: (len(v), v))


def software():
    names = listdir("/usr/lib/aarch64-linux-gnu")
    out = {
        "tensorrt": lib_versions(names, "libnvinfer.so."),
        "cudnn": lib_versions(names, "libcudnn.so."),
        "opencv": lib_versions(names, "libopencv_core.so."),
        "gstreamer": lib_versions(names, "libgstreamer-1.0.so."),
        "gdal": lib_versions(names, "libgdal.so."),
        "cuda": [n[5:] for n in listdir("/usr/local") if n.startswith("cuda-")],
    }
    v = read_text("/usr/local/cuda/version.json", 65536)
    if v:
        try:
            out["cuda_default"] = json.loads(v).get("cuda", {}).get("version")
        except ValueError:
            pass
    out["nvargus"] = exists("/usr/sbin/nvargus-daemon")
    return out


def interfaces():
    v4 = {}
    _, txt = run("ip_addr", ["ip", "-o", "-4", "addr", "show"])
    for line in txt.splitlines():
        f = line.split()
        if len(f) >= 4 and f[2] == "inet":
            v4.setdefault(f[1].rstrip(":"), []).append(f[3])
    out = []
    for name in listdir("/sys/class/net"):
        if name == "lo":
            continue
        base = "/sys/class/net/" + name
        out.append({
            "name": name,
            "mac": read_line(base + "/address"),
            "state": read_line(base + "/operstate"),
            "speed_mbps": read_num(base + "/speed"),
            "carrier": read_num(base + "/carrier"),
            "ipv4": v4.get(name, []),
            "virtual": "/virtual/" in realpath(base),
        })
    return out


def identity():
    d = {}
    d["hostname"] = read_line("/etc/hostname") if ROOT else socket.gethostname()
    d["serial"] = read_line("/proc/device-tree/serial-number")
    d["model"] = read_line("/proc/device-tree/model")
    d["l4t"] = d["l4t_raw"] = None
    rel = read_text("/etc/nv_tegra_release", 4096)
    if rel:
        d["l4t_raw"] = rel.splitlines()[0].strip() if rel.splitlines() else ""
        d["l4t"] = parse_l4t(rel)
    osr = read_text("/etc/os-release", 8192) or ""
    m = re.search(r'^PRETTY_NAME="?([^"\n]*)"?', osr, re.M)
    d["os"] = m.group(1) if m else None
    if ROOT:
        u = (read_line("/_cmd/uname.txt") or "").split()
        d["kernel"], d["arch"] = (u + [None, None])[:2]
    else:
        un = os.uname()
        d["kernel"], d["arch"] = un.release, un.machine
    d["user"], d["home"], d["groups"] = who()
    d["homes"] = [h for h in listdir("/home") if isdir("/home/" + h)]
    up = (read_line("/proc/uptime") or "").split()
    d["uptime_s"] = float(up[0]) if up else None
    d["boot_id"] = read_line("/proc/sys/kernel/random/boot_id")
    d["machine_id"] = read_line("/etc/machine-id")
    t = read_line("/_cmd/time.txt") if ROOT else None
    d["time_unix"] = float(t) if t else time.time()
    d["timezone"] = read_line("/etc/timezone") or (readlink("/etc/localtime") or "").replace(
        "/usr/share/zoneinfo/", "") or None
    synced = exists("/run/systemd/timesync/synchronized")
    if not synced:
        _, out = run("ntp", ["timedatectl", "show", "-p", "NTPSynchronized", "--value"], timeout=2.0)
        synced = out.strip() == "yes"
    d["ntp_synced"] = synced
    rtc = {"present": isdir("/sys/class/rtc/rtc0")}
    if rtc["present"]:
        rtc["name"] = read_line("/sys/class/rtc/rtc0/name")
        rtc["since_epoch"] = read_num("/sys/class/rtc/rtc0/since_epoch")
    d["rtc"] = rtc
    d["interfaces"] = interfaces()
    d["python"] = sys.version.split()[0]
    d["software"] = software()
    return d


# ──────────────────────────────── health ──────────────────────────────────

REAL_FS = {"ext4", "ext3", "ext2", "xfs", "btrfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk"}


def dev_kind(dev):
    if "nvme" in dev:
        return "nvme"
    if "mmcblk" in dev:
        return "sdcard"
    if re.match(r"^/dev/sd[a-z]", dev):
        return "usb"
    return "other"


def fake_statvfs():
    """Under --root: _cmd/statvfs.txt lines 'mount total free avail inodes_total inodes_avail'."""
    t = read_text("/_cmd/statvfs.txt") if ROOT else None
    out = {}
    for line in (t or "").splitlines():
        f = line.split()
        if len(f) == 6:
            out[f[0]] = [int(x) for x in f[1:]]
    return out


def disks():
    out, seen = [], set()
    fake = fake_statvfs()
    for line in (read_text("/proc/mounts", 1 << 20) or "").splitlines():
        f = line.split()
        if len(f) < 4:
            continue
        dev, mnt, fs = f[0], f[1].replace("\\040", " "), f[2]
        if fs not in REAL_FS or not dev.startswith("/dev/") or dev.startswith("/dev/loop"):
            continue
        if mnt.startswith(("/snap", "/var/snap", "/boot/efi")) or dev in seen:
            continue
        seen.add(dev)
        if mnt in fake:
            total, free, avail, itotal, iavail = fake[mnt]
        else:
            try:
                s = os.statvfs(P(mnt))
            except OSError:
                continue
            total, free, avail = s.f_blocks * s.f_frsize, s.f_bfree * s.f_frsize, s.f_bavail * s.f_frsize
            itotal, iavail = s.f_files, s.f_favail
        out.append({"mount": mnt, "device": dev, "fstype": fs, "kind": dev_kind(dev),
                    "readonly": "ro" in f[3].split(","), "total": total, "free": free, "avail": avail,
                    "inodes_total": itotal, "inodes_avail": iavail})
    return out


def gpu():
    g = {}
    for pat in ("/sys/devices/platform/bus@0/*.gpu/load", "/sys/devices/platform/*.gpu/load",
                "/sys/devices/*.gpu/load", "/sys/devices/platform/gpu.0/load", "/sys/devices/gpu.0/load",
                "/sys/devices/platform/bus@0/*.ga10b/load", "/sys/devices/*.ga10b/load"):
        hits = globp(pat)
        if hits:
            v = read_num(hits[0])
            if v is not None:
                g["load_pct"] = v / 10.0
                break
    for dv in globp("/sys/class/devfreq/*"):
        name = os.path.basename(dv)
        if "gpu" in name or "ga10b" in name or "gv11b" in name:
            g["devfreq"] = name
            g["freq_hz"] = read_num(dv + "/cur_freq")
            g["max_freq_hz"] = read_num(dv + "/max_freq")
            g["min_freq_hz"] = read_num(dv + "/min_freq")
            g["governor"] = read_line(dv + "/governor")
            break
    return g


def power_mode():
    out = {}
    s = read_text("/var/lib/nvpmodel/status", 4096)
    if s:
        m = re.search(r"pmode:\s*(\d+)", s)
        if m:
            out["id"] = int(m.group(1))
        m = re.search(r"fmode:\s*(\S+)", s)
        if m:
            out["fan_mode"] = m.group(1)
    conf = read_text("/etc/nvpmodel.conf", 1 << 20) or ""
    names = {int(i): n for i, n in re.findall(r"<\s*POWER_MODEL\s+ID=(\d+)\s+NAME=([^\s>]+)", conf)}
    if "id" in out:
        out["name"] = names.get(out["id"])
    m = re.search(r"<\s*PM_CONFIG\s+DEFAULT=(\d+)", conf)
    if m:
        out["default_id"] = int(m.group(1))
        out["default_name"] = names.get(out["default_id"])
    out["modes"] = [{"id": i, "name": n} for i, n in sorted(names.items())]
    return out


def rails():
    out = []
    for hw in globp("/sys/bus/i2c/drivers/ina3221/*/hwmon/hwmon*"):
        for i in range(1, 9):
            label = read_line("%s/in%d_label" % (hw, i))
            if label is None:
                continue
            mv = read_num("%s/in%d_input" % (hw, i))
            ma = read_num("%s/curr%d_input" % (hw, i))
            mw = round(mv * ma / 1000.0, 1) if mv is not None and ma is not None else None
            out.append({"label": label, "mv": mv, "ma": ma, "mw": mw})
    return out


def fan():
    f = {}
    for hw in globp("/sys/class/hwmon/hwmon*"):
        name = read_line(hw + "/name")
        if name == "pwmfan":
            f["pwm"] = read_num(hw + "/pwm1")
        elif name in ("pwm_tach", "tach"):
            f["rpm"] = read_num(hw + "/rpm")
        if "rpm" not in f and exists(hw + "/fan1_input"):
            f["rpm"] = read_num(hw + "/fan1_input")
    return f


def health():
    d = {}
    la = (read_line("/proc/loadavg") or "").split()
    if len(la) >= 4:
        d["loadavg"] = [float(x) for x in la[:3]]
        d["tasks"] = la[3]
    cpus = []
    for line in (read_text("/proc/stat", 65536) or "").splitlines():
        if not line.startswith("cpu"):
            continue
        f = line.split()
        vals = [int(x) for x in f[1:9]] + [0] * (8 - len(f[1:9]))
        cpus.append({"name": f[0], "total": sum(vals), "idle": vals[3] + vals[4], "iowait": vals[4]})
    d["cpu_jiffies"] = cpus
    d["cpu_count"] = len([c for c in cpus if c["name"] != "cpu"])
    mem = {}
    for line in (read_text("/proc/meminfo", 65536) or "").splitlines():
        k, _, v = line.partition(":")
        v = v.split()
        if v and k in ("MemTotal", "MemAvailable", "MemFree", "SwapTotal", "SwapFree",
                       "Cached", "Buffers", "CmaTotal", "CmaFree"):
            mem[k] = int(v[0])
    d["mem_kb"] = mem
    th = []
    for z in globp("/sys/class/thermal/thermal_zone*"):
        t = read_num(z + "/temp")
        if t is not None and t > -40000:
            th.append({"zone": read_line(z + "/type"), "temp_c": round(t / 1000.0, 1)})
    d["thermal"] = th
    d["gpu"] = gpu()
    freqs = [read_num(p) for p in globp("/sys/devices/system/cpu/cpu[0-9]*/cpufreq/scaling_cur_freq")]
    d["cpu_freq_khz"] = [f for f in freqs if f is not None]
    mx = [read_num(p) for p in globp("/sys/devices/system/cpu/cpu[0-9]*/cpufreq/cpuinfo_max_freq")]
    mx = [f for f in mx if f is not None]
    d["cpu_max_freq_khz"] = max(mx) if mx else None
    d["power_mode"] = power_mode()
    d["rails"] = rails()
    d["fan"] = fan()
    d["oc_events"] = {os.path.basename(p): read_num(p)
                      for p in globp("/sys/class/hwmon/hwmon*/oc*_event_cnt")}
    d["disks"] = disks()
    return d


# ─────────────────────────────── services ─────────────────────────────────

CORE_UNITS = ["basir-hil.service", "basir-bridge.service", "basir-agent.service",
              "camera_logger.service", "ir-camera-up.service", "nvargus-daemon.service", "nvgetty.service"]
UNIT_PROPS = ["Id", "Description", "LoadState", "ActiveState", "SubState", "UnitFileState",
              "MainPID", "NRestarts", "Result", "FragmentPath", "DropInPaths", "WorkingDirectory",
              "ExecStart", "User", "Restart", "ActiveEnterTimestampMonotonic",
              "InactiveEnterTimestampMonotonic", "ExecMainStartTimestampMonotonic",
              "ExecMainStatus", "ExecMainCode"]


def to_int(v, default=0):
    try:
        return int(v)
    except (TypeError, ValueError):
        return default


def services():
    units = list(CORE_UNITS)
    _, txt = run("list_unit_files", ["systemctl", "list-unit-files", "--no-legend", "--no-pager",
                                     "basir*", "camera*", "*logger*", "mohajer*"], timeout=4.0)
    for line in txt.splitlines():
        f = line.split()
        if f and f[0].endswith(".service") and f[0] not in units and "@" not in f[0]:
            units.append(f[0])
    code, txt = run("systemctl_show", ["systemctl", "show", "--no-pager", "-p", ",".join(UNIT_PROPS)]
                    + units, timeout=5.0)
    if code is None:
        raise RuntimeError("systemctl is not available")
    out = []
    for b in parse_systemctl_show(txt):
        frag = b.get("FragmentPath") or ""
        uf = parse_unit_file(read_text(frag, 65536)) if frag else {}
        drop = [p for p in (b.get("DropInPaths") or "").split() if p]
        for p in drop:
            uf.update(parse_unit_file(read_text(p, 65536)))
        out.append({
            "name": b.get("Id"),
            "description": b.get("Description"),
            "load": b.get("LoadState"),
            "active": b.get("ActiveState"),
            "sub": b.get("SubState"),
            "enabled": b.get("UnitFileState") or None,
            "main_pid": to_int(b.get("MainPID")),
            "restarts": to_int(b.get("NRestarts")),
            "result": b.get("Result"),
            "restart_policy": b.get("Restart"),
            "fragment": frag or None,
            "dropins": drop,
            "workdir": b.get("WorkingDirectory") or uf.get("WorkingDirectory"),
            "exec": parse_exec(b.get("ExecStart")) or (uf.get("ExecStart") or "").split(),
            "user": b.get("User") or uf.get("User"),
            "active_enter_mono_us": to_int(b.get("ActiveEnterTimestampMonotonic")),
            "inactive_enter_mono_us": to_int(b.get("InactiveEnterTimestampMonotonic")),
            "exec_main_start_mono_us": to_int(b.get("ExecMainStartTimestampMonotonic")),
            "exec_main_status": to_int(b.get("ExecMainStatus")),
            "stdout": uf.get("StandardOutputPath"),
            "stderr": uf.get("StandardErrorPath"),
        })
    return {"units": out}


# ─────────────────────────────── processes ────────────────────────────────

WATCH_COMM = {"basir", "camera_logger", "mohajer_replay", "basir_fixed_tx", "nvargus-daemon",
              "trtexec", "cc1plus", "make", "cmake", "ninja", "gst-launch-1.0"}
PY_HINTS = ("masih_web_bridge", "basir_agent", "pty_bridge", "camstream", "serial_log", "cam_rec",
            "mohajer", "basir_fixed_tx", "camcal")


def user_names():
    if ROOT:
        return {}
    try:
        import pwd
        return {p.pw_uid: p.pw_name for p in pwd.getpwall()}
    except Exception:
        return {}


def processes():
    me, parent = os.getpid(), os.getppid()
    try:
        tck = os.sysconf("SC_CLK_TCK")
    except (ValueError, OSError, AttributeError):
        tck = 100
    names = user_names()
    out, total = [], 0
    for entry in listdir("/proc"):
        if not entry.isdigit():
            continue
        total += 1
        pid = int(entry)
        if pid in (me, parent):
            continue
        comm = read_line("/proc/%d/comm" % pid)
        if comm is None:
            continue
        raw = None
        if comm not in WATCH_COMM:
            if not comm.startswith("python"):
                continue
            raw = read_bytes("/proc/%d/cmdline" % pid, 4096) or b""
            if not any(h.encode() in raw for h in PY_HINTS):
                continue
        if raw is None:
            raw = read_bytes("/proc/%d/cmdline" % pid, 4096) or b""
        cmd = raw.replace(b"\0", b" ").decode("utf-8", "replace").strip()
        statline = read_text("/proc/%d/stat" % pid, 4096) or ""
        rest = statline[statline.rfind(")") + 2:].split()
        if len(rest) < 20:
            continue
        status = read_text("/proc/%d/status" % pid, 16384) or ""
        m = re.search(r"^VmRSS:\s+(\d+)", status, re.M)
        rss = int(m.group(1)) if m else None
        m = re.search(r"^Uid:\s+(\d+)", status, re.M)
        uid = int(m.group(1)) if m else None
        fds = listdir("/proc/%d/fd" % pid)
        devs = set()
        for fd in fds:
            t = readlink("/proc/%d/fd/%s" % (pid, fd))
            if t and t.startswith(("/dev/tty", "/dev/video", "/dev/serial", "/dev/pts/")):
                devs.add(t)
        exe = readlink("/proc/%d/exe" % pid)
        out.append({
            "pid": pid, "ppid": to_int(rest[1]), "comm": comm, "state": rest[0],
            "cmdline": cmd[:600], "exe": exe,
            "exe_deleted": bool(exe and exe.endswith(" (deleted)")),
            "cwd": readlink("/proc/%d/cwd" % pid),
            "uid": uid, "user": names.get(uid) if uid is not None else None,
            "start_s": round(to_int(rest[19]) / float(tck), 2),
            "cpu_s": round((to_int(rest[11]) + to_int(rest[12])) / float(tck), 2),
            "threads": to_int(rest[17]), "rss_kb": rss,
            "fd_readable": bool(fds), "devices": sorted(devs),
        })
    return {"total": total, "watched": out}


# ──────────────────────────────── builds ──────────────────────────────────

SHA_RE = re.compile(r"^Basir_HIL_([0-9a-f]{7,40})(?:_(.+))?$")
BUILD_DIRS = ("build", "build-gs", "build_redi", "build-jetson", "build_jetson")
CLASS_MARKERS = ("LomaTrtMatcher", "LomaMatcher", "RediTrtMatcher", "LightGlueMatcher", "EDMMatcher",
                 "SIFTMatcher", "RawReplayMatcher", "ClassicalLocalizer", "ClassicalGridFilter",
                 "GroundSpeedWorker", "MasihController", "SmartCropTracker", "FrameLogger",
                 "UiSerialLink", "MapTilesLoader", "PacingScheduler", "DEMLoader", "AglTracker",
                 "nvarguscamerasrc", "LightGlueDecoupleOnnxRunner")
KEY_SECTIONS = {"data", "map", "processing", "streamer", "hil_serial", "matcher", "ground_speed", "masih",
                "hil_camera_serial", "ui_serial", "classical", "pipeline", "smart_crop", "replay", "agl",
                "camera", "serial", "output", "logging", "frame_log", "redi", "loma", "poori"}
LIT_RE = re.compile(rb"(?<=\x00)([a-z][a-z0-9_]{1,40}(?:\.[a-z0-9_]{1,60}){1,2})(?=\x00)")
WORD_RE = re.compile(rb"(?<=\x00)([a-z][a-z0-9_]{2,60})(?=\x00)")
LIB_RE = re.compile(rb"(?<=\x00)(lib[A-Za-z0-9_+.-]{1,80}\.so(?:\.[0-9a-z.]+)?)(?=\x00)")


def scan_binary(path, matcher_suffixes):
    """What a BASIR binary itself says: the config keys it reads, its classes, its libraries."""
    data = read_bytes(path, 512 << 20)
    if data is None:
        return {"scan_error": "unreadable"}
    keys = set()
    for m in LIT_RE.finditer(data):
        s = m.group(1).decode("ascii", "replace")
        if s.split(".", 1)[0] in KEY_SECTIONS:
            keys.add(s)
    words = set(m.group(1).decode("ascii", "replace") for m in WORD_RE.finditer(data))
    return {
        "cfg_keys": sorted(keys),
        "matcher_keys": sorted(k for k in matcher_suffixes if k in words),
        "classes": [c for c in CLASS_MARKERS if c.encode() in data],
        "libs": sorted(set(m.group(1).decode("ascii", "replace") for m in LIB_RE.finditer(data))),
        "sha256": hashlib.sha256(data).hexdigest(),
    }


def ldd(binary, ld_paths):
    env = dict(os.environ)
    env["LD_LIBRARY_PATH"] = ":".join(p for p in ld_paths if p)
    code, txt = run("ldd", ["ldd", binary], timeout=8.0, env=env)
    if code is None:
        return None
    missing = []
    for line in txt.splitlines():
        if "not found" in line:
            missing.append(line.split("=>")[0].strip())
    return {"missing": missing, "ok": code == 0 and not missing}


def resolve_cfg_path(value, base_dir):
    if not value:
        return None
    if value.startswith("/"):
        return value
    return os.path.normpath(os.path.join(base_dir, value))


OUTPUT_HINTS = ("output", "archive", "log_dir", "log_file", "sent_tx", "save", "dump", "out_dir",
                "frame_log_dir", "record")
PATH_EXT = (".onnx", ".engine", ".plan", ".tif", ".tiff", ".raw", ".hdr", ".txt", ".bmos", ".tsv",
            ".csv", ".json", ".bin", ".npy", ".png", ".jpg", ".cfg", ".mbtiles")


def section_enabled(kv, section):
    """BASIR's '<section>.enabled' flag; a section without one is on (matchers default to on)."""
    v = kv.get(section + ".enabled") if section else None
    return v is None or v.strip().lower() in ("1", "true", "yes", "on")


def camera_mode(kv):
    """The live camera is on: BASIR takes its frames from the camera and never reads [data]."""
    return kv.get("hil_camera_serial.enabled", "false").strip().lower() in ("1", "true", "yes", "on")


def cfg_paths(kv, base_dir):
    """Every key whose value is a path, classified and checked for existence. With the live camera on, the
    recording in [data] is not read: its paths are "unused", never missing inputs."""
    out = []
    camera = camera_mode(kv)
    for k, v in kv.items():
        if not v or " " in v.strip():
            continue
        looks = v.startswith("/") or (("/" in v or v.lower().endswith(PATH_EXT))
                                      and not re.match(r"^[0-9.+-]+$", v))
        if not looks or v.startswith(("http:", "https:")):
            continue
        p = resolve_cfg_path(v, base_dir)
        leaf = k.rsplit(".", 1)[-1]
        if not section_enabled(kv, k.rsplit(".", 1)[0] if "." in k else ""):
            kind = "disabled"
        elif camera and k.startswith("data."):
            kind = "unused"
        elif p.startswith("/dev/"):
            kind = "device"
        elif p.startswith(("/tmp/", "/run/")):
            kind = "runtime"
        elif any(h in leaf for h in OUTPUT_HINTS):
            kind = "output"
        else:
            kind = "input"
        e = {"key": k, "value": v, "path": p, "kind": kind, "exists": exists(p)}
        if kind == "output" and not e["exists"]:
            parent = os.path.dirname(p.rstrip("/"))
            e["parent_exists"] = exists(parent) or exists(os.path.dirname(parent))
        out.append(e)
    return out


def load_cfg(path, depth=0):
    """(kv, dups, sections, text, includes) with BASIR's top-level include merged under it."""
    raw = read_bytes(path, 4 << 20)
    if raw is None:
        return None
    text = raw.decode("utf-8", "replace")
    kv, dups, sections = parse_cfg(text)
    includes = []
    inc = kv.get("include")
    if inc and depth < 5:
        inc_path = resolve_cfg_path(inc, os.path.dirname(path))
        base = load_cfg(inc_path, depth + 1)
        includes.append(inc_path)
        if base:
            merged = dict(base[0])
            merged.update({k: v for k, v in kv.items() if k != "include"})
            kv = merged
            includes += base[4]
    return kv, dups, sections, text, includes, raw


def config_summary(path, base_dir, full=False):
    r = load_cfg(path)
    if r is None:
        return {"name": os.path.basename(path), "path": path, "error": "unreadable"}
    kv, dups, sections, text, includes, raw = r
    s = st(path)
    paths = cfg_paths(kv, base_dir)
    missing = [p for p in paths if p["kind"] == "input" and not p["exists"]]
    role, made_from = cfg_role(text)
    # the two configs of a board are read whole wherever they are: Station keeps them in step
    full = full or os.path.basename(path) in ROLE_NAMES or role is not None
    out = {
        "name": os.path.basename(path), "path": path, "size": len(raw),
        "mtime": s["mtime"] if s else None, "md5": hashlib.md5(raw).hexdigest(),
        "label": cfg_label(text, os.path.basename(path)), "sections": sections,
        "n_keys": len(kv), "duplicates": dups, "includes": includes,
        "missing_inputs": len(missing), "missing_examples": [p["path"] for p in missing[:4]],
        "matcher_types": sorted(set(v for k, v in kv.items()
                                    if k.startswith("matcher.") and k.endswith(".type")
                                    and kv.get(k[:-5] + ".enabled", "true").lower() in ("1", "true", "yes", "on"))),
        # what a config is for, readable without its keys: a flight config has the live camera on,
        # a dataset config names the recording it replays
        "camera": camera_mode(kv),
        "data_file": kv.get("data.file") or None,
        "lens": [num(kv.get("map.lens_cx")), num(kv.get("map.lens_cy"))] if kv.get("map.lens_cx") else None,
        "role": role,
        "made_from": made_from,
    }
    if full:
        out["text"] = text
        out["kv"] = kv
        out["paths"] = paths
    return out


def git_info(path):
    head = read_line(path + "/.git/HEAD")
    if not head:
        return None
    if head.startswith("ref: "):
        ref = head[5:].strip()
        sha = read_line(path + "/.git/" + ref)
        if not sha:
            for line in (read_text(path + "/.git/packed-refs", 1 << 20) or "").splitlines():
                if line.endswith(" " + ref):
                    sha = line.split()[0]
                    break
        return {"ref": ref, "commit": sha}
    return {"ref": None, "commit": head}


def moj_dirs(units):
    out = []
    for h in listdir("/home"):
        p = "/home/%s/Desktop/moj" % h
        if isdir(p):
            out.append(p)
    for u in units:
        wd = (u.get("workdir") or "").rstrip("/")
        if wd and os.path.basename(wd).startswith("Basir_HIL"):
            parent = os.path.dirname(wd)
            if isdir(parent) and parent not in out:
                out.append(parent)
    return out


def build_info(path, name, active_cfgs, matcher_suffixes):
    b = {"name": name, "path": path, "is_link": islink(path)}
    if b["is_link"]:
        b["link_target"] = readlink(path)
    b["real"] = realpath(path)
    m = SHA_RE.match(name)
    if m:
        b["commit_from_name"] = m.group(1)
        b["name_suffix"] = m.group(2)
    s = st(path)
    b["mtime"] = s["mtime"] if s else None
    b["deployed_commit"] = read_line(path + "/DEPLOYED_COMMIT")
    rel = read_text(path + "/release.json", 65536)
    if rel:
        try:
            b["release"] = json.loads(rel)
        except ValueError:
            b["release_error"] = "release.json is not valid JSON"
    man = read_text(path + "/DEPLOY_MANIFEST.txt", 65536)
    if man:
        b["manifest"] = parse_manifest(man)
    b["git"] = git_info(path)
    b["has_source"] = isdir(path + "/src")
    b["tools"] = {"masih_web_bridge": isfile(path + "/tools/masih_web_bridge.py")}
    rs_path = path + "/run_basir_hil.sh"
    rs_text = read_text(rs_path, 262144)
    home = "/" + "/".join(path.strip("/").split("/")[:2]) if path.startswith("/home/") else "/home/vns"
    if rs_text is not None:
        rs = parse_run_script(rs_text, home)
        rs["path"] = rs_path
        rs_st = st(rs_path)
        rs["mtime"] = rs_st["mtime"] if rs_st else None
        rs["executable"] = bool(rs_st and rs_st["mode"] & 0o111)
        b["run_script"] = rs
    b["binaries"], b["flags"], b["cmake"] = [], {}, None
    for d in BUILD_DIRS:
        p = "%s/%s/basir" % (path, d)
        s = st(p)
        if s and stat.S_ISREG(s["mode"]):
            e = {"rel": d + "/basir", "size": s["size"], "mtime": s["mtime"],
                 "exec": bool(s["mode"] & 0o111)}
            if DEEP and time_left():
                e.update(scan_binary(p, matcher_suffixes))
                ld_paths = (b.get("run_script") or {}).get("ld_paths") or []
                e["ldd"] = ldd(P(p), [P(x) for x in ld_paths])
            b["binaries"].append(e)
        for target in ("basir_lib", "basir"):
            fm = read_text("%s/%s/CMakeFiles/%s.dir/flags.make" % (path, d, target), 1 << 20)
            if fm:
                b["flags"]["%s/%s" % (d, target)] = parse_flags_make(fm)
        if b["cmake"] is None:
            cc = read_text("%s/%s/CMakeCache.txt" % (path, d), 4 << 20)
            if cc:
                b["cmake"] = parse_cmake_cache(cc)
                b["cmake"]["dir"] = d
    cfgs, backups, dirs = [], [], []
    for f in listdir(path + "/config"):
        full = path + "/config/" + f
        if f.endswith(".cfg") and isfile(full):
            cfgs.append(config_summary(full, path, full=full in active_cfgs))
        elif isdir(full) and not islink(full):
            # folders in config/: the .deleted_<time> folders of earlier deletions, or folders put there by hand
            dirs.append({"name": f, "entries": count_entries(full, 100000) or 0})
        elif ".cfg." in f or f.endswith((".bak", ".orig")):
            backups.append(f)
    b["configs"] = cfgs
    b["config_backups"] = backups
    b["config_dirs"] = dirs
    return b


def config_archives(moj):
    """What Station set aside from the builds' config folders: <moj>/.config_archive/<build>_<time>/ (and the
    <build>_backups/ folder of the copies it keeps before each edit), with the names each holds."""
    root = moj + "/" + ARCHIVE_DIR
    out = []
    for name in listdir(root):
        d = root + "/" + name
        if not isdir(d) or islink(d):
            continue
        names = listdir(d)
        s = st(d)
        out.append({"path": d, "name": name, "entries": names[:400], "count": len(names), "truncated": len(names) > 400,
                    "mtime": s["mtime"] if s else None})
    return out


def matcher_suffix_set(paths):
    out = set()
    for p in paths:
        r = load_cfg(p)
        if r:
            for k in r[0]:
                if k.startswith("matcher."):
                    parts = k.split(".")
                    if len(parts) == 3:
                        out.add(parts[2])
    return out


def builds(units):
    dirs = moj_dirs(units)
    entries = []
    for m in dirs:
        for name in listdir(m):
            p = m + "/" + name
            if name.startswith("Basir_HIL") and isdir(p):
                entries.append((p, name))
    # also any unit that runs a Basir_HIL directory outside the moj folders
    for u in units:
        wd = (u.get("workdir") or "").rstrip("/")
        if wd and isdir(wd) and wd not in [e[0] for e in entries] and "Basir_HIL" in wd:
            entries.append((wd, os.path.basename(wd)))
    active = set()
    for p, _ in entries:
        rs = read_text(p + "/run_basir_hil.sh", 262144)
        if rs:
            home = "/" + "/".join(p.strip("/").split("/")[:2]) if p.startswith("/home/") else "/home/vns"
            c = parse_run_script(rs, home)["vars"].get("CONFIG")
            if c:
                active.add(c)
                active.add(realpath(c))
    suffixes = matcher_suffix_set(a for a in active if isfile(a))
    out, by_real = [], {}
    entries.sort(key=lambda e: islink(e[0]))           # real directories first
    for p, name in entries:
        real = realpath(p)
        if islink(p) and real in by_real:
            out.append({"name": name, "path": p, "is_link": True, "link_target": readlink(p),
                        "real": real, "alias_of": by_real[real]})
            continue
        if not time_left():
            out.append({"name": name, "path": p, "truncated": True})
            continue
        b = build_info(p, name, active, suffixes)
        by_real[real] = name
        out.append(b)
    rel = read_text("/opt/basir-agent/release.json", 65536)
    agent_release = None
    if rel:
        try:
            agent_release = json.loads(rel)
        except ValueError:
            agent_release = {"error": "not valid JSON"}
    hist = {}
    archives = []
    for m in dirs:
        for hn in ("basir_symlink_history.txt", "basir_service_history.txt"):
            t = tail_lines(m + "/" + hn, 30)
            if t:
                hist[m + "/" + hn] = t["lines"]
        archives += config_archives(m)
    return {"moj_dirs": dirs, "builds": out, "agent_release": agent_release, "history": hist,
            "active_configs": sorted(active), "config_archives": archives}


# ───────────────────────────────── data ───────────────────────────────────

def magic(path):
    b = read_bytes(path, 8) or b""
    if b.startswith(b"\xff\xd8"):
        return "jpeg"
    if b.startswith(b"\x89PNG"):
        return "png"
    if b.startswith(b"RIFF"):
        return "webp"
    return None


def tiles_info(root):
    e = {"root": root, "exists": isdir(root), "zooms": {}}
    if not e["exists"]:
        return e
    for z in listdir(root):
        if z.isdigit() and isdir(root + "/" + z):
            xs = listdir(root + "/" + z)
            e["zooms"][z] = {"columns": len(xs)}
            if xs:
                e["zooms"][z]["x_min"] = min(int(x) for x in xs if x.isdigit()) if any(
                    x.isdigit() for x in xs) else None
                e["zooms"][z]["x_max"] = max(int(x) for x in xs if x.isdigit()) if any(
                    x.isdigit() for x in xs) else None
                col = root + "/" + z + "/" + xs[len(xs) // 2]
                ys = listdir(col)
                if ys:
                    e["zooms"][z]["sample"] = ys[0]
                    e["zooms"][z]["format"] = magic(col + "/" + ys[0])
    return e


def data(build_report):
    out = {"moj": [], "tiles": [], "dem": [], "datasets": [], "models": []}
    dirs = build_report.get("moj_dirs", []) if build_report else []
    for m in dirs:
        e = {"path": m, "entries": [], "engines": [], "runtime_libs": listdir(m + "/runtime_libs"),
             "libs": listdir(m + "/libs")}
        for n in listdir(m):
            p = m + "/" + n
            s = st(p, follow=False)
            e["entries"].append({"name": n, "dir": isdir(p), "link": islink(p),
                                 "target": readlink(p) if islink(p) else None,
                                 "size": s["size"] if s else None, "mtime": s["mtime"] if s else None})
        for p in globp(m + "/LoMa/engines/*.engine") + globp(m + "/*/engines/*.engine"):
            if p in [x["path"] for x in e["engines"]]:
                continue
            s = st(p)
            eng = {"path": p, "size": s["size"] if s else None, "mtime": s["mtime"] if s else None}
            if DEEP and time_left():
                eng["md5"] = file_hash(p, "md5")
            e["engines"].append(eng)
        out["moj"].append(e)
    seen = set()
    for b in (build_report or {}).get("builds", []):
        for c in b.get("configs", []):
            if "kv" not in c:
                continue
            kv = c["kv"]
            t = kv.get("map.tiles_root")
            if t and t not in seen:
                seen.add(t)
                out["tiles"].append(tiles_info(resolve_cfg_path(t, b["path"])))
            dem = kv.get("map.dem_path")
            if dem and dem not in seen:
                seen.add(dem)
                p = resolve_cfg_path(dem, b["path"])
                s = st(p)
                d = {"path": p, "exists": s is not None, "size": s["size"] if s else None}
                if p.endswith(".raw"):
                    d["hdr_exists"] = exists(p[:-4] + ".hdr")
                out["dem"].append(d)
            f = kv.get("data.file")
            if f and f not in seen:
                seen.add(f)
                p = resolve_cfg_path(f, b["path"])
                s = st(p)
                ds = {"file": p, "exists": s is not None, "size": s["size"] if s else None}
                imgs = kv.get("data.images_dir")
                if imgs:
                    ip = resolve_cfg_path(imgs, b["path"])
                    ds["images_dir"] = ip
                    ds["images_exist"] = isdir(ip)
                    if DEEP and ds["images_exist"] and time_left():
                        ds["images"] = count_entries(ip)
                gps = os.path.join(os.path.dirname(p), "timestamps_gps.txt")
                ds["gps_track"] = exists(gps)
                out["datasets"].append(ds)
            for p in c.get("paths", []):
                if p["kind"] == "input" and p["path"].endswith((".onnx", ".engine", ".plan")):
                    if p["path"] not in seen:
                        seen.add(p["path"])
                        s = st(p["path"])
                        out["models"].append({"key": p["key"], "path": p["path"], "exists": s is not None,
                                              "size": s["size"] if s else None})
    return out


# ──────────────────────────────── devices ─────────────────────────────────

def devices():
    serial = []
    for pat in ("/dev/ttyTHS*", "/dev/ttyUSB*", "/dev/ttyACM*", "/dev/ttyTCU*"):
        for p in globp(pat):
            s = st(p)
            dev = realpath("/sys/class/tty/%s/device" % os.path.basename(p))
            serial.append({"path": p, "readable": os.access(P(p), os.R_OK),
                           "writable": os.access(P(p), os.W_OK),
                           "mode": oct(s["mode"] & 0o777) if s else None,
                           # the UART controller (3100000.serial = UARTA, pins 8/10 on Orin and Xavier)
                           "controller": os.path.basename(dev) if dev else None})
    by_id = [{"link": "/dev/serial/by-id/" + n, "target": realpath("/dev/serial/by-id/" + n)}
             for n in listdir("/dev/serial/by-id")]
    video = []
    for n in listdir("/sys/class/video4linux"):
        video.append({"path": "/dev/" + n, "name": read_line("/sys/class/video4linux/%s/name" % n),
                      "exists": exists("/dev/" + n)})
    v_by_id = [{"link": "/dev/v4l/by-id/" + n, "target": realpath("/dev/v4l/by-id/" + n)}
               for n in listdir("/dev/v4l/by-id")]
    usb = []
    for d in listdir("/sys/bus/usb/devices"):
        base = "/sys/bus/usb/devices/" + d
        vid = read_line(base + "/idVendor")
        if not vid or ":" in d:
            continue
        usb.append({"port": d, "id": "%s:%s" % (vid, read_line(base + "/idProduct")),
                    "product": read_line(base + "/product"), "manufacturer": read_line(base + "/manufacturer"),
                    "speed_mbps": read_num(base + "/speed", float)})
    return {"serial": serial, "serial_by_id": by_id, "video": video, "video_by_id": v_by_id, "usb": usb,
            "gettys": gettys()}


def gettys():
    """Login prompts on serial lines, with the unit that runs each (a getty on MOHAJER's pins eats its packets)."""
    out = []
    for pid in listdir("/proc"):
        if not pid.isdigit():
            continue
        cmd = read_text("/proc/%s/cmdline" % pid, 4096) or ""
        args = [a for a in cmd.split("\0") if a]
        if not args or not os.path.basename(args[0]).endswith("getty"):
            continue
        tty = next((a for a in reversed(args) if a.startswith("tty")), None)
        cg = read_text("/proc/%s/cgroup" % pid, 4096) or ""
        unit = next(iter(re.findall(r"([\w@.-]+\.service)", cg)), None)
        if tty:
            out.append({"tty": "/dev/" + tty, "unit": unit})
    return out


# ────────────────────────────────── runs ──────────────────────────────────
# A recording is what a board saved of a flight or a test: a BASIR run folder (run_outputs/run_*, with
# frames_log.tsv and frames/) or a camera-logger session (~/Camera_logger/<n>_<date>/, with timestamps.txt,
# serial_full.txt and frame_*.jpg beside them). The folder date is the board's clock, which resets at boot, so
# nothing here trusts a name or a modification time: what a recording holds is read from its own rows.

RUN_KEY_FILES = ("frames_log.tsv", "timestamps_hil.txt", "basir_tx_sent.tsv", "basir.log", "config_used.cfg")
LOGGER_KEY_FILES = ("timestamps.txt", "serial_full.txt", "serial_full.bin", "serial_log.bin", "config.txt")
KEY_DIRS = ("frames", "ir")
IMG_EXT = (".jpg", ".jpeg", ".png")


def run_roots(build_report, home):
    roots = []

    def add(p, kind):
        if p and p not in [r[0] for r in roots]:
            roots.append((p, kind))

    for b in (build_report or {}).get("builds", []):
        for c in b.get("configs", []):
            kv = c.get("kv")
            if kv and kv.get("processing.run_archive_root"):
                r = kv["processing.run_archive_root"]
                if not r.startswith("/"):
                    r = os.path.normpath(os.path.join(b["path"], r))
                add(r, "basir")
        add(b["path"] + "/run_outputs", "basir")
    if home:
        add(home + "/Desktop/Important_temp/run_outputs", "basir")
        add(home + "/Camera_logger", "logger")
    return roots


def list_runs(build_report, home):
    """Every recording under the run roots, cheaply: counts and sizes of the key files only. A logger session
    holds tens of thousands of JPEGs, so its folder is counted, never stat-ed file by file."""
    out = []
    for root, kind in run_roots(build_report, home):
        e = {"root": root, "kind": kind, "exists": isdir(root), "runs": [], "empty": 0}
        if not e["exists"]:
            out.append(e)
            continue
        for n in listdir(root):
            if not time_left():
                e["truncated"] = True
                break
            d = root + "/" + n
            if kind == "basir" and not n.startswith("run_"):
                continue
            if not isdir(d):
                continue
            names = listdir(d)
            few = len(names) <= 200
            keep = LOGGER_KEY_FILES if kind == "logger" else RUN_KEY_FILES
            files, sub, images = {}, {}, 0
            for f in names:
                if f.startswith("frame_") and f.endswith(IMG_EXT):
                    images += 1
                    continue
                if not (few or f in keep or f in KEY_DIRS or f.startswith("README")):
                    continue
                p = d + "/" + f
                s = st(p)
                if not s:
                    continue
                if stat.S_ISDIR(s["mode"]):
                    sub[f] = count_entries(p, 500000)
                else:
                    files[f] = s["size"]
            if kind == "logger" and files.get("timestamps.txt", 0) < 400 and not sub and not images:
                e["empty"] += 1
                continue
            s = st(d)
            ir = sub.get("ir")
            e["runs"].append({"name": n, "path": d, "mtime": s["mtime"] if s else None, "kind": kind,
                              "files": files, "dirs": sub, "images": images or (sub.get("frames") or 0),
                              # the thermal camera's frames, beside its own timestamps.txt (logger 2.0)
                              "ir_images": max(ir - 1, 0) if ir else 0})
        out.append(e)
    return out


def dir_size(path, cap=2000000):
    """What deleting a recording frees: the bytes, files and images under it (walked with scandir, symlinks
    not followed), and how long ago anything in its top two levels was written (a folder BASIR or the
    logger still writes into is a few seconds old). Capped at `cap` entries and by the probe's budget."""
    out = {"path": path, "exists": isdir(path), "bytes": 0, "files": 0, "images": 0, "newest_age_s": None,
           "complete": True}
    if not out["exists"]:
        return out
    now = time.time()
    newest = None
    stack = [(P(path), 0)]
    seen = 0
    while stack:
        d, depth = stack.pop()
        try:
            it = os.scandir(d)
        except OSError:
            out["complete"] = False
            continue
        with it:
            for e in it:
                seen += 1
                if seen >= cap or (seen % 4096 == 0 and not time_left()):
                    out["complete"] = False
                    stack = []
                    break
                try:
                    s = e.stat(follow_symlinks=False)
                except OSError:
                    continue
                if depth <= 1 and (newest is None or s.st_mtime > newest):
                    newest = s.st_mtime
                if e.is_dir(follow_symlinks=False):
                    stack.append((e.path, depth + 1))
                    continue
                out["files"] += 1
                out["bytes"] += s.st_size
                if e.name.lower().endswith(IMG_EXT):
                    out["images"] += 1
    s = st(path)
    if s and (newest is None or s["mtime"] > newest):
        newest = s["mtime"]
    if newest is not None:
        out["newest_age_s"] = round(max(now - newest, 0.0), 1)
    return out


def table(path, cols, limit=256 << 20):
    """Chosen columns of a TSV; NUL bytes left by a power loss are dropped."""
    raw = read_bytes(path, limit)
    if not raw:
        return []
    lines = raw.replace(b"\0", b"").decode("utf-8", "replace").splitlines()
    if not lines:
        return []
    h = lines[0].split("\t")
    ix = [h.index(c) if c in h else -1 for c in cols]
    rows = []
    for ln in lines[1:]:
        q = ln.split("\t")
        rows.append([q[i] if 0 <= i < len(q) else "" for i in ix])
    return rows


def rows_of(path, cols):
    """The chosen columns of a TSV, row by row (a logger session's table is 30 MB and more)."""
    try:
        fh = open(P(path), "rb")
    except OSError:
        return
    with fh:
        head = fh.readline().replace(b"\0", b"").decode("utf-8", "replace").rstrip("\r\n").split("\t")
        ix = [head.index(c) if c in head else -1 for c in cols]
        for raw in fh:
            q = raw.replace(b"\0", b"").decode("utf-8", "replace").rstrip("\r\n").split("\t")
            yield [q[i] if 0 <= i < len(q) else "" for i in ix]


def num(s):
    try:
        v = float(s)
        return v if math.isfinite(v) else None
    except (TypeError, ValueError):
        return None


def main_tsv(d):
    res = [q for q in listdir(d) if q.endswith(".tsv") and not q.endswith(
        ("_classical.tsv", "tx_sent.tsv", ".inputs.tsv", ".attempts.tsv", "_ground_speed.tsv",
         "frames_log.tsv"))]
    return d + "/" + sorted(res, key=len)[0] if res else ""


BUCKET_S = 10.0          # flight detection works on ten-second buckets
FLIGHT_MIN_S = 300.0     # a flight is at least five minutes of flying; an engine run-up is not
AIR_SPEED_MPS = 12.0     # the median ground speed of a bucket above this is flying
AIR_VIBRATION_CV = 0.06  # without a position: |a| varying by more than this (std / mean) is a running airframe
GAP_BUCKETS = 3          # a short quiet stretch inside a flight does not end it


def flight_window(samples):
    """Where in a recording the airplane flew: (window or None, seconds of airframe vibration). `samples` is
    (t, speed, acc, alt) per frame; speed and alt are
    None without a navigation position, acc is |accelerometer| (None if missing). A bucket flies when its
    median ground speed is above AIR_SPEED_MPS, or, in a bucket with no speed, when its |a| vibrates; the
    window runs from the first flight of at least FLIGHT_MIN_S to the end of the last one. With positions,
    a window whose surroundings never changed altitude by 30 m is no flight (a noisy speed on the ground)."""
    buckets = {}
    for t, v, a, h in samples:
        b = int(t // BUCKET_S)
        e = buckets.get(b)
        if e is None:
            e = buckets[b] = [[], 0, 0.0, 0.0, []]
        if v is not None:
            e[0].append(v)
        if a is not None:
            e[1] += 1
            e[2] += a
            e[3] += a * a
        if h is not None:
            e[4].append(h)
    if not buckets:
        return None, 0.0
    air = {}
    used_speed = 0
    vib = 0
    for b, (sp, n, s1, s2, _) in buckets.items():
        shaking = False
        if n >= 8 and s1 > 0:
            mu = s1 / n
            shaking = math.sqrt(max(s2 / n - mu * mu, 0.0)) / mu > AIR_VIBRATION_CV
        vib += 1 if shaking else 0
        if len(sp) >= 5:
            sp.sort()
            air[b] = sp[len(sp) // 2] > AIR_SPEED_MPS
            used_speed += 1
        else:
            air[b] = shaking
    runs, start, last = [], None, None
    for b in sorted(air):
        if not air[b]:
            continue
        if start is None:
            start = last = b
        elif b - last <= GAP_BUCKETS + 1:
            last = b
        else:
            runs.append((start, last))
            start = last = b
    if start is not None:
        runs.append((start, last))
    runs = [r for r in runs if (r[1] - r[0] + 1) * BUCKET_S >= FLIGHT_MIN_S]
    if not runs:
        return None, vib * BUCKET_S
    b0, b1 = runs[0][0], runs[-1][1]
    # altitude over the flight and three minutes either side (the ground it left and came back to)
    alts = sorted(h for b in range(b0 - 18, b1 + 19) for h in buckets.get(b, [None, 0, 0, 0, []])[4])
    if len(alts) > 20 and alts[int(len(alts) * 0.97)] - alts[int(len(alts) * 0.03)] < 30.0:
        return None, vib * BUCKET_S          # fast on paper, never climbed: INS drift on a bench
    t0 = min(buckets) * BUCKET_S
    return {"takeoff_s": b0 * BUCKET_S - t0, "landing_s": (b1 + 1) * BUCKET_S - t0,
            "flight_s": (b1 - b0 + 1) * BUCKET_S, "basis": "nav" if used_speed * 2 >= len(buckets) else "imu",
            "runs": len(runs)}, vib * BUCKET_S


def count_lines(path, cap=400 << 20):
    """Lines in a big text file, counted in chunks; None past `cap` bytes."""
    s = st(path)
    if not s or s["size"] > cap:
        return None
    n = 0
    try:
        with open(P(path), "rb") as fh:
            while True:
                chunk = fh.read(4 << 20)
                if not chunk:
                    break
                n += chunk.count(b"\n")
    except OSError:
        return None
    return n


def to_deg(v, as_rad):
    return v * 57.29577951308232 if as_rad else v


def analyze_run(d, keep_track=0):
    """What a recording holds and whether it flew: the which_run_flew.py evidence (nav, gps, imu, each enough
    alone) for BASIR runs and logger sessions alike, plus the takeoff time, the MOHAJER frame counters and
    whether images and packets are all there. keep_track > 0 also returns about that many positions."""
    name = os.path.basename(d.rstrip("/"))
    r = {"run": name, "path": d, "kind": "unknown", "paired": 0, "rows": 0, "images": 0, "ir_images": 0,
         "packet_rows": 0, "serial_rows": None, "fc_lo": None, "fc_hi": None,
         "nav": 0, "pos_source": None, "lat_lo": None, "lat_hi": None, "lon_lo": None, "lon_hi": None,
         "alt_lo": None, "alt_hi": None, "v_max": 0.0, "t0": None, "t1": None, "gps": 0, "gps_span_m": 0.0,
         "gps_alt_lo": None, "gps_alt_hi": None, "acc_cv": 0.0, "geo_ok": 0, "tx_valid": 0, "tx_rows": 0,
         "log_gap_s": None, "window": None, "vibration_s": 0.0}
    names = listdir(d)
    if isfile(d):
        # a frame table itself (a HIL config's data.file, e.g. a rebased timestamps file): read like the
        # recording it comes from, by its columns
        head = (read_text(d, 65536) or "").split("\n", 1)[0].replace("\0", "").rstrip("\r").split("\t")
        if "wall_unix_sec" in head and "fus_lat_deg" in head:
            r["kind"] = "basir_run"
            cols = ["wall_unix_sec", "fus_lat_deg", "fus_lon_deg", "fus_alt_m", "fus_vn_mps", "fus_ve_mps",
                    "imu_acc_x_g", "imu_acc_y_g", "imu_acc_z_g", "mohajer_frame_counter"]
        elif "camera_unix" in head:
            r["kind"] = "logger_session"
            cols = ["camera_unix", "fus_lat", "fus_lon", "fus_alt", "fus_vn", "fus_ve", "imu_acc_x", "imu_acc_y",
                    "imu_acc_z", "matchbox_frame_counter", "nav_lat", "nav_lon", "nav_alt", "nav_vn", "nav_ve",
                    "f9p_lat", "f9p_lon", "f9p_height"]
        else:
            r["error"] = "not a frame table: no camera_unix or wall_unix_sec column"
            r["evidence"], r["flew"] = [], False
            return r
        src = d
        names = []
    elif "frames_log.tsv" in names:
        r["kind"] = "basir_run"
        cols = ["wall_unix_sec", "fus_lat_deg", "fus_lon_deg", "fus_alt_m", "fus_vn_mps", "fus_ve_mps",
                "imu_acc_x_g", "imu_acc_y_g", "imu_acc_z_g", "mohajer_frame_counter"]
        src = d + "/frames_log.tsv"
        r["images"] = count_entries(d + "/frames", 1000000) or 0
    elif "timestamps.txt" in names:
        r["kind"] = "logger_session"
        cols = ["camera_unix", "fus_lat", "fus_lon", "fus_alt", "fus_vn", "fus_ve", "imu_acc_x", "imu_acc_y",
                "imu_acc_z", "matchbox_frame_counter", "nav_lat", "nav_lon", "nav_alt", "nav_vn", "nav_ve",
                "f9p_lat", "f9p_lon", "f9p_height"]
        src = d + "/timestamps.txt"
        r["images"] = sum(1 for n in names if n.startswith("frame_") and n.endswith(IMG_EXT))
        r["ir_images"] = count_entries(d + "/ir", 1000000) or 0
    else:
        r["error"] = "no frames_log.tsv or timestamps.txt"
        r["evidence"], r["flew"] = [], False
        return r
    rows = []
    for q in rows_of(src, cols):
        t = num(q[0])
        if not t:
            continue
        fc = num(q[9])
        lat, lon, alt, vn, ve = num(q[1]), num(q[2]), num(q[3]), num(q[4]), num(q[5])
        src_pos = "fus"
        if r["kind"] == "logger_session" and not (lat and abs(lat) > 1e-9):
            lat, lon, alt, vn, ve = num(q[10]), num(q[11]), num(q[12]), num(q[13]), num(q[14])
            src_pos = "nav"
            if not (lat and abs(lat) > 1e-9):
                lat, lon, alt, vn, ve = num(q[15]), num(q[16]), num(q[17]), None, None
                src_pos = "gps"
        a = [num(q[6]), num(q[7]), num(q[8])]
        mag = math.sqrt(a[0] ** 2 + a[1] ** 2 + a[2] ** 2) if None not in a else None
        rows.append((t, fc, lat, lon, alt, vn, ve, mag, src_pos))
    r["rows"] = r["paired"] = len(rows)
    r["evidence"], r["flew"] = [], False
    if not rows:
        return r
    r["t0"], r["t1"] = rows[0][0], rows[-1][0]
    r["minutes"] = (r["t1"] - r["t0"]) / 60.0
    fcs = [int(x[1]) for x in rows if x[1] and x[1] > 0]
    r["packet_rows"] = len(fcs)
    if fcs:
        r["fc_lo"], r["fc_hi"] = min(fcs), max(fcs)
    pos = [x for x in rows if x[2] and abs(x[2]) > 1e-9 and x[3] is not None]
    if pos:
        # radians in some logs, degrees in others (fus_units=auto): the median says which, so that a few rows the
        # serial link garbled (1e34, or a column shifted by one) cannot turn a whole route into degrees. Those rows
        # are dropped: a position outside the globe, or more than 5 degrees from the route's median.
        mid = sorted(abs(x[2]) for x in pos)[len(pos) // 2]
        as_rad = mid < 3.2
        lim_la, lim_lo = (math.pi / 2, math.pi) if as_rad else (90.0, 180.0)
        pos = [x for x in pos if abs(x[2]) <= lim_la and abs(x[3]) <= lim_lo]
        if pos:
            mla = to_deg(sorted(x[2] for x in pos)[len(pos) // 2], as_rad)
            mlo = to_deg(sorted(x[3] for x in pos)[len(pos) // 2], as_rad)
            pos = [x for x in pos if abs(to_deg(x[2], as_rad) - mla) <= 5.0 and abs(to_deg(x[3], as_rad) - mlo) <= 5.0]
    r["nav"] = len(pos)
    if pos:
        srcs = {}
        for x in pos:
            srcs[x[8]] = srcs.get(x[8], 0) + 1
        r["pos_source"] = max(srcs, key=srcs.get)
        lats = [to_deg(x[2], as_rad) for x in pos]
        lons = [to_deg(x[3], as_rad) for x in pos]
        r["lat_lo"], r["lat_hi"], r["lon_lo"], r["lon_hi"] = min(lats), max(lats), min(lons), max(lons)
        alts = [x[4] for x in pos if x[4] is not None]
        if alts:
            r["alt_lo"], r["alt_hi"] = min(alts), max(alts)
        r["v_max"] = max(math.hypot(x[5] or 0.0, x[6] or 0.0) for x in pos)
        if keep_track:
            step = max(1, len(pos) // keep_track)
            r["track"] = [[round(la, 6), round(lo, 6)] for la, lo in list(zip(lats, lons))[::step]]
    mags = [x[7] for x in rows if x[7]]
    if len(mags) > 20:
        mu = sum(mags) / len(mags)
        r["acc_cv"] = math.sqrt(sum((x - mu) ** 2 for x in mags) / len(mags)) / mu
    pos_ts = {x[0] for x in pos}
    r["window"], r["vibration_s"] = flight_window([
        (x[0], math.hypot(x[5] or 0.0, x[6] or 0.0) if x[0] in pos_ts else None, x[7],
         x[4] if x[0] in pos_ts else None) for x in rows])
    if r["kind"] == "logger_session":
        r["serial_rows"] = count_lines(d + "/serial_full.txt")
        if r["serial_rows"] is not None:
            r["serial_rows"] = max(r["serial_rows"] - 1, 0)
    else:
        m = main_tsv(d)
        r["main_tsv"] = os.path.basename(m) if m else None
        if m:
            lat0 = lon0 = None
            for ok, gv, glat, glon, galt in rows_of(m, ["geo_estimate_ok", "gps_valid", "gps_lat_deg",
                                                        "gps_lon_deg", "gps_alt_m"]):
                if ok.strip() in ("1", "true", "True"):
                    r["geo_ok"] += 1
                glat, glon, galt = num(glat), num(glon), num(galt)
                if gv.strip() in ("1", "true", "True") and glat and glon and abs(glat) > 1e-6:
                    r["gps"] += 1
                    if lat0 is None:
                        lat0, lon0 = glat, glon
                    dx = (glon - lon0) * 111320.0 * math.cos(math.radians(lat0))
                    r["gps_span_m"] = max(r["gps_span_m"], math.hypot(dx, (glat - lat0) * 110540.0))
                    if galt is not None:
                        r["gps_alt_lo"] = galt if r["gps_alt_lo"] is None else min(r["gps_alt_lo"], galt)
                        r["gps_alt_hi"] = galt if r["gps_alt_hi"] is None else max(r["gps_alt_hi"], galt)
        for (g,) in rows_of(d + "/basir_tx_sent.tsv", ["valid_LL"]):
            r["tx_rows"] += 1
            if g.strip() == "1":
                r["tx_valid"] += 1
        # the recording stopped before BASIR did (a full disk): the log outlives the frame log
        a, b = st(d + "/basir.log"), st(d + "/frames_log.tsv")
        if a and b:
            r["log_gap_s"] = a["mtime"] - b["mtime"]
    grng = (r["gps_alt_hi"] - r["gps_alt_lo"]) if r["gps_alt_hi"] is not None else 0.0
    w = r["window"]
    r["evidence"] = [e for e, c in (("nav", bool(w) and w["basis"] == "nav"),
                                    ("gps", r["gps_span_m"] > 500 or grng > 50),
                                    ("imu", bool(w) and w["basis"] == "imu")) if c]
    r["flew"] = bool(r["evidence"])
    return r


def tiff_geo(path):
    """Size, geographic box and nodata of an uncompressed strip GeoTIFF DEM, from its header; or None."""
    try:
        return _tiff_geo(path)
    except (ValueError, IndexError, KeyError, OverflowError) as e:
        return None
    except Exception:
        return None


def _tiff_geo(path):
    import struct
    b = read_bytes(path, 1 << 20)
    if not b or b[:2] not in (b"II", b"MM"):
        return None
    e = "<" if b[:2] == b"II" else ">"
    if struct.unpack(e + "H", b[2:4])[0] != 42:
        return None
    off = struct.unpack(e + "I", b[4:8])[0]
    n = struct.unpack(e + "H", b[off:off + 2])[0]
    sizes = {1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 12: 8, 16: 8}
    tags = {}
    for i in range(n):
        ent = b[off + 2 + i * 12: off + 14 + i * 12]
        tag, typ, cnt = struct.unpack(e + "HHI", ent[:8])
        total = sizes.get(typ, 1) * cnt
        raw = ent[8:8 + total] if total <= 4 else b[struct.unpack(e + "I", ent[8:12])[0]:][:total]
        tags[tag] = (typ, cnt, raw)

    def vals(tag, fmt):
        t = tags.get(tag)
        return list(struct.unpack(e + fmt * t[1], t[2])) if t else None

    w, h = (vals(256, "H" if tags.get(256, (3,))[0] == 3 else "I") or [0])[0], \
           (vals(257, "H" if tags.get(257, (3,))[0] == 3 else "I") or [0])[0]
    scale, tie = vals(33550, "d"), vals(33922, "d")
    if not (w and h and scale and tie):
        return None
    nod = None
    if 42113 in tags:
        try:
            nod = float(tags[42113][2].split(b"\0")[0].decode())
        except ValueError:
            pass
    comp = (vals(259, "H") or [1])[0]
    rps = (vals(278, "H" if tags.get(278, (3,))[0] == 3 else "I") or [h])[0]
    strips = vals(273, "I" if tags.get(273, (4,))[0] == 4 else "H")
    bits = (vals(258, "H") or [16])[0]
    fmt = (vals(339, "H") or [1])[0]
    return {"width": w, "height": h, "lon0": tie[3], "lat0": tie[4], "dx": scale[0], "dy": scale[1],
            "nodata": nod, "plain": comp == 1 and rps == 1 and bits == 16 and strips is not None and len(strips) == h,
            "strips": strips, "signed": fmt == 2, "endian": e}


def dem_value(path, g, lat, lon):
    """The DEM's value at a point, read straight from the file (one 2-byte read), or None outside it."""
    import struct
    col = int((lon - g["lon0"]) / g["dx"])
    row = int((g["lat0"] - lat) / g["dy"])
    if not (0 <= col < g["width"] and 0 <= row < g["height"]):
        return None
    if not g["plain"]:
        return 0
    try:
        with open(P(path), "rb") as fh:
            fh.seek(g["strips"][row] + col * 2)
            return struct.unpack(g["endian"] + ("h" if g["signed"] else "H"), fh.read(2))[0]
    except (OSError, struct.error):
        return None


def coverage(d, tiles_root, dem_path, zoom=18, ring=4, samples=400):
    """Does the board hold the map under a recording's track? The tile under every sampled point, the whole
    (2*ring+1)^2 square around each (the patch BASIR cuts), and the DEM's value at the point."""
    a = analyze_run(d, keep_track=samples * 4)
    out = {"path": d, "tiles_root": tiles_root, "zoom": zoom, "points": 0, "under": 0, "ring_samples": 0,
           "ring_complete": 0, "ring_worst_pct": None, "dem_path": dem_path, "dem_points": 0, "dem_valid": 0,
           "has_position": bool(a.get("track")), "error": a.get("error")}
    track = a.get("track") or []
    if not track:
        return out
    step = max(1, len(track) // samples)
    pts = track[::step]
    out["track"] = pts
    n = 2.0 ** zoom
    seen = {}

    def have(x, y):
        k = (x, y)
        if k not in seen:
            seen[k] = exists("%s/%d/%d/%d.png" % (tiles_root, zoom, x, y))
        return seen[k]

    worst = 1.0
    for i, (lat, lon) in enumerate(pts):
        x = int((lon + 180.0) / 360.0 * n)
        y = int((1.0 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2.0 * n)
        out["points"] += 1
        out["under"] += 1 if have(x, y) else 0
        if i % 4 == 0 and time_left():
            got = sum(1 for dx in range(-ring, ring + 1) for dy in range(-ring, ring + 1) if have(x + dx, y + dy))
            tot = (2 * ring + 1) ** 2
            out["ring_samples"] += 1
            out["ring_complete"] += 1 if got == tot else 0
            worst = min(worst, got / float(tot))
    out["ring_worst_pct"] = round(100.0 * worst, 1) if out["ring_samples"] else None
    g = tiff_geo(dem_path) if dem_path else None
    if g:
        out["dem_box"] = [g["lat0"] - g["height"] * g["dy"], g["lat0"], g["lon0"], g["lon0"] + g["width"] * g["dx"]]
        for lat, lon in pts[::4]:
            v = dem_value(dem_path, g, lat, lon)
            out["dem_points"] += 1
            if v is not None and (g["nodata"] is None or v != g["nodata"]):
                out["dem_valid"] += 1
    return out


# ─────────────────────── the datasets a serial HIL can replay ───────────────────────

HIL_TABLES = ("timestamps.txt", "timestamps_hil.txt")
HIL_MAX_DATASETS = 60      # frame tables looked at, at most
MAP_SCAN_DEPTH = 3         # levels under <moj>/data/map searched for tile trees and DEM files
MAP_SCAN_DIRS = 4000       # folders looked at in that search, at most
TRACK_POINTS = 400         # positions of a track the map is checked under (as --coverage)
DEM_EXT = (".tif", ".tiff")


def frame_columns(path):
    """`logger` when a frame table has the camera_unix column BASIR's dataset reader takes (a logger
    session's timestamps.txt, a dataset folder's, the timestamps_hil.txt made from a BASIR run), else None."""
    head = (read_text(path, 65536) or "").split("\n", 1)[0].replace("\0", "").rstrip("\r").split("\t")
    return "logger" if "camera_unix" in head else None


def image_count(d):
    """The images a dataset's folder holds (frame_*.jpg of a logger session, a frames/ folder's files)."""
    return sum(1 for n in listdir(d) if n.lower().endswith(IMG_EXT))


def is_tile_root(d):
    """A z/x/y tile tree: a zoom folder (a number) holding column folders (numbers)."""
    for z in listdir(d):
        if z.isdigit() and 0 < int(z) <= 22 and isdir(d + "/" + z):
            for x in listdir(d + "/" + z)[:4]:
                if x.isdigit() and isdir(d + "/" + z + "/" + x):
                    return True
    return False


def scan_maps(bases):
    """Tile trees and DEM GeoTIFFs under `bases`, MAP_SCAN_DEPTH levels down; a tile tree is never walked into."""
    roots, dems, seen = [], [], set()
    todo = [(b.rstrip("/"), 0) for b in bases]
    while todo and len(seen) < MAP_SCAN_DIRS and time_left():
        d, depth = todo.pop(0)
        if d in seen or not isdir(d):
            continue
        seen.add(d)
        if is_tile_root(d):
            roots.append(d)
            continue
        for n in listdir(d):
            p = d + "/" + n
            if n.lower().endswith(DEM_EXT) and isfile(p):
                dems.append(p)
            elif depth < MAP_SCAN_DEPTH and not n.startswith(".") and not n.isdigit() and isdir(p):
                todo.append((p, depth + 1))
    return roots, dems


def tile_xy(lat, lon, zoom=18):
    n = 2.0 ** zoom
    return (int((lon + 180.0) / 360.0 * n),
            int((1.0 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2.0 * n))


def copy_of_a_dataset(p):
    """A frame table without images that only shadows a dataset: the copy of a session's table one folder up
    (varamin1/timestamps.txt above varamin1/5_…/timestamps.txt and its images), or a session's own sub-stream
    (the ir/ folder of a logger session whose thermal images were not copied). Such a table is not listed."""
    up = os.path.dirname(p)
    if any(isfile(up + "/" + t) for t in HIL_TABLES):
        return True
    for n in listdir(p):
        c = p + "/" + n
        if isdir(c) and any(isfile(c + "/" + t) for t in HIL_TABLES) and image_count(c):
            return True
    return False


def hil_datasets(build_report, data_report, runs_report, only=None):
    """Every dataset a serial-HIL config can replay on this board, each with the maps and DEMs under its track.

    A dataset is a frame table with BASIR's camera_unix column and the images beside it: a folder under
    <moj>/data (one or two levels down) with timestamps.txt and its images, a dataset a config names (data.file
    and data.images_dir), a logger session (timestamps.txt and frame_*.jpg) and a BASIR run a HIL was made from
    (timestamps_hil.txt and frames/). Maps are the tile trees and DEMs the GeoTIFFs under <moj>/data/map and
    where the configs keep theirs. For each dataset the probe reads its table (rows, times, track) and, as
    --coverage does, counts the track's points that have their z18 tile in each map and a DEM value in each DEM.
    `only`: just these frame tables (a switch checks the one it writes). Read-only, within the time budget."""
    moj = (build_report or {}).get("moj_dirs", [])
    named_tiles, named_dems, cands, seen = [], [], [], set()

    def add(f, images, kind):
        f = f.rstrip("/")
        if f in seen or (only and f not in only) or len(cands) >= HIL_MAX_DATASETS:
            return
        seen.add(f)
        cands.append((f, images.rstrip("/"), kind))

    for b in (build_report or {}).get("builds", []):
        for c in b.get("configs", []):
            kv = c.get("kv") or {}
            for k, into in (("map.tiles_root", named_tiles), ("map.dem_path", named_dems)):
                v = kv.get(k)
                if v:
                    p = resolve_cfg_path(v, b["path"]).rstrip("/")
                    if p not in into:
                        into.append(p)
    for ds in (data_report or {}).get("datasets", []):
        if ds.get("exists") and ds.get("images_dir") and ds.get("images_exist"):
            add(ds["file"], ds["images_dir"], "config")
    for m in moj:
        level = [m + "/data"]
        for _ in range(2):
            nxt = []
            for d in level:
                for n in listdir(d):
                    p = d + "/" + n
                    if n.startswith(".") or n == "map" or not isdir(p):
                        continue
                    nxt.append(p)
                    for t in HIL_TABLES:
                        if isfile(p + "/" + t):
                            images = p + "/frames" if isdir(p + "/frames") and not image_count(p) else p
                            if not image_count(images) and copy_of_a_dataset(p):
                                continue
                            add(p + "/" + t, images, "data")
            level = nxt
    for root in runs_report or []:
        for e in root.get("runs", []):
            f = e.get("files") or {}
            if e.get("kind") == "logger" and f.get("timestamps.txt", 0) >= 400 and e.get("images", 0) > 0:
                add(e["path"] + "/timestamps.txt", e["path"], "logger")
            elif e.get("kind") == "basir" and isfile(e["path"] + "/timestamps_hil.txt") and isdir(e["path"] + "/frames"):
                add(e["path"] + "/timestamps_hil.txt", e["path"] + "/frames", "basir_run")
    bases = [m + "/data/map" for m in moj]
    for p in named_tiles + named_dems:
        parent = os.path.dirname(p)
        if parent not in bases and parent.count("/") >= 2:
            bases.append(parent)
    found_roots, found_dems = scan_maps(bases)
    maps = []
    for r in named_tiles + found_roots:
        if r not in [x["root"] for x in maps] and isdir(r):
            info = tiles_info(r)
            z = info["zooms"].get("18") or {}
            maps.append({"root": r, "named": r in named_tiles, "zooms": sorted(int(k) for k in info["zooms"]),
                         "x_min": z.get("x_min"), "x_max": z.get("x_max")})
    dems = []
    for p in named_dems + found_dems:
        if p in [x["path"] for x in dems] or not isfile(p):
            continue
        g = tiff_geo(p)
        dems.append({"path": p, "named": p in named_dems, "geo": g,
                     "box": [g["lat0"] - g["height"] * g["dy"], g["lat0"], g["lon0"], g["lon0"] + g["width"] * g["dx"]] if g else None})
    out = []
    # one dataset reached by two paths (a clean-name link beside a folder whose name has spaces or brackets, which
    # the station refuses to write into a config): listed once, the config's own path first, else the plain one
    plain = re.compile(r"^[A-Za-z0-9/._+@-]+$")
    by_real = {}
    for c in cands:
        k = realpath(c[0]) or c[0]
        o = by_real.get(k)
        if o is None or (o[2] != "config" and (c[2] == "config" or (not plain.match(o[0]) and plain.match(c[0])))):
            by_real[k] = c
    cands = [c for c in cands if by_real.get(realpath(c[0]) or c[0]) is c]
    for f, images, kind in cands:
        e = {"file": f, "images_dir": images, "kind": kind, "name": os.path.basename(os.path.dirname(f)),
             "rows": 0, "images": 0, "t0": None, "t1": None, "has_position": False, "columns": None,
             "serial_full_file": None, "box": None, "maps": [], "dems": []}
        out.append(e)
        if not time_left():
            e["error"] = "budget"
            continue
        try:
            e["columns"] = frame_columns(f)
            e["images"] = image_count(images)
            serial = os.path.dirname(f) + "/serial_full.txt"
            if isfile(serial):
                e["serial_full_file"] = serial
            a = analyze_run(f, keep_track=TRACK_POINTS * 4)
            if a.get("error"):
                e["error"] = a["error"]
            e["rows"], e["t0"], e["t1"] = a.get("rows", 0), a.get("t0"), a.get("t1")
            track = a.get("track") or []
            e["has_position"] = bool(track)
            if not track:
                continue
            e["box"] = [a["lat_lo"], a["lat_hi"], a["lon_lo"], a["lon_hi"]]
            pts = track[::max(1, len(track) // TRACK_POINTS)]
            xs = [tile_xy(la, lo)[0] for la, lo in pts]
            for m in maps:
                if 18 not in m["zooms"] or (m["x_min"] is not None and (max(xs) < m["x_min"] or min(xs) > m["x_max"])):
                    continue
                have = {}
                hit = 0
                for la, lo in pts:
                    k = tile_xy(la, lo)
                    if k not in have:
                        have[k] = exists("%s/18/%d/%d.png" % (m["root"], k[0], k[1]))
                    hit += 1 if have[k] else 0
                if hit:
                    e["maps"].append({"path": m["root"], "points": len(pts), "hit": hit})
            for d in dems:
                g, bx = d["geo"], d["box"]
                if not g or e["box"][1] < bx[0] or e["box"][0] > bx[1] or e["box"][3] < bx[2] or e["box"][2] > bx[3]:
                    continue
                sample = pts[::4]
                hit = 0
                for la, lo in sample:
                    v = dem_value(d["path"], g, la, lo)
                    if v is not None and (g["nodata"] is None or v != g["nodata"]):
                        hit += 1
                if hit:
                    e["dems"].append({"path": d["path"], "points": len(sample), "hit": hit})
            e["maps"].sort(key=lambda x: (-x["hit"], x["path"]))
            e["dems"].sort(key=lambda x: (-x["hit"], x["path"]))
        except Exception as ex:  # one unreadable dataset must not hide the others
            e["error"] = "%s: %s" % (type(ex).__name__, str(ex)[:200])
    for d in dems:
        d.pop("geo", None)
    return {"datasets": out, "maps": maps, "dems": dems}


# ───────────────────────────── what BASIR is doing now ─────────────────────────────

ANSI_RE = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]")


def logger_runtime(units, home):
    """What the camera logger is writing now: its newest session and how fresh each stream is. The age of
    the last write says whether the day camera, the thermal camera and MOHAJER's serial still flow."""
    u = next((x for x in units if x.get("name") == "camera_logger.service"), None)
    out = {"active": bool(u and u.get("active") == "active"), "pid": (u or {}).get("main_pid") or None,
           "session": None, "rgb_age_s": None, "ir_age_s": None, "serial_age_s": None,
           "rgb_bytes": None, "ir_bytes": None, "serial_bytes": None, "version": None}
    root = home + "/Camera_logger"
    best = None
    for n in listdir(root):
        head = n.split("_", 1)[0]
        if head.isdigit() and isdir(root + "/" + n) and (best is None or int(head) > best[0]):
            best = (int(head), n)
    if not best:
        return out
    d = root + "/" + best[1]
    out["session"] = d
    now = time.time()
    for key, f in (("rgb", "timestamps.txt"), ("ir", "ir/timestamps.txt"), ("serial", "serial_full.txt")):
        x = st(d + "/" + f)
        if x:
            out[key + "_bytes"] = x["size"]
            out[key + "_age_s"] = round(now - x["mtime"], 1)
    return out


LINK_STATUS_RE = re.compile(r"MOHAJER pkts=(?P<mpkts>\d+) bytes=(?P<mbytes>\d+)"
                            r"|(?P<who>Serial|Poori)\+Camera HIL staged idle: pkts=(?P<pkts>\d+) bytes=(?P<bytes>\d+)")


def link_status(text, head=""):
    """The autopilot's packets from the newest status line of whichever link runs, and which link it is:
    "Serial HIL: idle… MOHAJER pkts=…", or with the live camera "Serial+Camera HIL staged idle: pkts=…"
    (MOHAJER) and "Poori+Camera HIL staged idle: pkts=… crc_fail=…" (Poori)."""
    out = {"mohajer_pkts": None, "mohajer_bytes": None, "link": None, "crc_fail": None}
    for ln in reversed(text.splitlines()):
        m = LINK_STATUS_RE.search(ln)
        if not m:
            continue
        if m.group("mpkts") is not None:
            out.update(mohajer_pkts=int(m.group("mpkts")), mohajer_bytes=int(m.group("mbytes")), link="mohajer")
        else:
            c = re.search(r"crc_fail=(\d+)", ln)
            out.update(mohajer_pkts=int(m.group("pkts")), mohajer_bytes=int(m.group("bytes")),
                       link="poori" if m.group("who") == "Poori" else "mohajer", crc_fail=int(c.group(1)) if c else None)
        return out
    both = head + "\n" + text
    if re.search(r"Poori HIL: |Poori\+Camera HIL", both):
        out["link"] = "poori"
    elif re.search(r"MOHAJER pkts=|Serial\+Camera HIL|Serial HIL: ", both):
        out["link"] = "mohajer"
    return out


def runtime(units):
    """What the running BASIR says it is doing, read from the tail of its own log: MOHAJER packets seen, the
    config and dataset it loaded, errors. The log is found through the service's main process."""
    u = next((x for x in units if x.get("name") == "basir-hil.service"), None)
    pid = (u or {}).get("main_pid") or 0
    out = {"pid": pid or None, "log": None, "run_dir": None, "log_age_s": None, "config": None,
           "mohajer_pkts": None, "mohajer_bytes": None, "paired": None, "frames_loaded": None,
           "errors": 0, "last_error": None, "frames_saved": None, "serial_port_owner": None,
           "link": None, "crc_fail": None}
    if not pid:
        return out
    log = None
    for fd in listdir("/proc/%d/fd" % pid):
        t = readlink("/proc/%d/fd/%s" % (pid, fd))
        if t and t.endswith("/basir.log"):
            log = t
            break
    if not log:
        log = (u or {}).get("stdout")
    if not log:
        return out
    out["log"] = log
    out["run_dir"] = os.path.dirname(log) if log.endswith("/basir.log") else None
    s = st(log)
    if s:
        out["log_age_s"] = 1.0 if ROOT else max(time.time() - s["mtime"], 0.0)     # (a fake root's files are old)
    tail = tail_lines(log, 400, 262144)
    head = (read_text(log, 65536) or "")
    text = ANSI_RE.sub("", "\n".join((tail or {}).get("lines", [])))
    head = ANSI_RE.sub("", head)
    out.update(link_status(text, head))
    for ln in reversed(text.splitlines()):
        m = re.search(r"pairer: paired=(\d+)", ln)
        if m:
            out["paired"] = int(m.group(1))
            break
    # the run's own log starts at this start; a service log that holds many starts is read from its end
    own = bool(out["run_dir"])

    def last(rx, s):
        m = None
        for m in re.finditer(rx, s):
            pass
        return m

    m = (re.search(r"loaded (\d+) frames", head) if own else None) or last(r"loaded (\d+) frames", text)
    if m:
        out["frames_loaded"] = int(m.group(1))
    m = (re.search(r"Loaded config from: (\S+)", head) if own else None) or last(r"Loaded config from: (\S+)", text)
    if m:
        out["config"] = m.group(1)
    errs = [ln for ln in ((head + "\n" if own else "") + text).splitlines() if "/ERR]" in ln]
    out["errors"] = len(errs)
    out["last_error"] = errs[-1][:240] if errs else None
    if DEEP and out["run_dir"]:
        out["frames_saved"] = count_entries(out["run_dir"] + "/frames", 1000000)
    return out


# ────────────────────────────────── main ──────────────────────────────────

def path_stat(path):
    """Is `path` on the board, and what is it: a file (its size) or a folder (how many entries)."""
    s = st(path)
    out = {"path": path, "exists": s is not None, "kind": None, "size": None, "entries": None, "mtime": None}
    if s is None:
        return out
    out["mtime"] = s["mtime"]
    if stat.S_ISDIR(s["mode"]):
        out["kind"] = "dir"
        out["entries"] = count_entries(path, 1000000)
    elif stat.S_ISREG(s["mode"]):
        out["kind"] = "file"
        out["size"] = s["size"]
    else:
        out["kind"] = "other"
    return out


def read_file_entry(path):
    """A small text file as the station edits it: its exact text and the md5 it was read at."""
    raw = read_bytes(path, (1 << 20) + 1)
    if raw is None:
        return {"path": path, "exists": exists(path), "error": "unreadable"}
    if len(raw) > (1 << 20):
        return {"path": path, "exists": True, "error": "larger than 1 MB"}
    s = st(path) or {}
    return {"path": path, "exists": True, "text": raw.decode("utf-8", "replace"), "md5": hashlib.md5(raw).hexdigest(),
            "size": len(raw), "mode": oct(s.get("mode", 0) & 0o7777), "uid": s.get("uid"),
            "is_link": islink(path), "real": realpath(path)}


def clean(o):
    """JSON-safe: non-finite floats become null."""
    if isinstance(o, float):
        return o if math.isfinite(o) else None
    if isinstance(o, dict):
        return {str(k): clean(v) for k, v in o.items()}
    if isinstance(o, (list, tuple)):
        return [clean(v) for v in o]
    return o


def selftest():
    assert parse_l4t("# R36 (release), REVISION: 4.3, GCID: 38968081, BOARD: generic") == "36.4.3"
    kv, dups, secs = parse_cfg("include = base.cfg\n[map]\n lens_cx = 713.6 # pp\nlens_cx=1;x\n"
                               "[matcher.1]\ntype = loma_trt\n# [x]\n;y=2\n")
    assert kv == {"include": "base.cfg", "map.lens_cx": "1", "matcher.1.type": "loma_trt"}, kv
    assert dups == ["map.lens_cx"] and secs == ["map", "matcher.1"], (dups, secs)
    blocks = parse_systemctl_show("Id=a.service\nMainPID=12\n\nId=b.service\nMainPID=0\n")
    assert [b["Id"] for b in blocks] == ["a.service", "b.service"]
    assert parse_exec("{ path=/x/run.sh ; argv[]=/x/run.sh --a ; ignore_errors=no ; }") == ["/x/run.sh", "--a"]
    rs = parse_run_script('BASE_DIR="/home/vns/Desktop/moj/Basir_HIL"\nMOJ_DIR="$(dirname "$BASE_DIR")"\n'
                          'BINARY="$BASE_DIR/build/basir"\nCONFIG="$BASE_DIR/config/a.cfg"\n'
                          'export LD_LIBRARY_PATH="\\\n$BASE_DIR/build:\\\n$MOJ_DIR/libs:\\\n$HOME/ortfix/lib:\\\n'
                          '${LD_LIBRARY_PATH:-}"\nexec "$BINARY" "$CONFIG" --no-viz --quiet >> "$LOGFILE" 2>&1\n')
    assert rs["vars"]["CONFIG"] == "/home/vns/Desktop/moj/Basir_HIL/config/a.cfg", rs
    assert rs["vars"]["MOJ_DIR"] == "/home/vns/Desktop/moj", rs
    assert rs["no_viz"] and rs["quiet"], rs
    assert rs["ld_paths"] == ["/home/vns/Desktop/moj/Basir_HIL/build", "/home/vns/Desktop/moj/libs",
                              "/home/vns/ortfix/lib"], rs["ld_paths"]
    assert parse_flags_make("CXX_DEFINES = -DBASIR_HAS_LOMA=1 -DFOO -DBAR=2\n") == [
        "BAR=2", "BASIR_HAS_LOMA", "FOO"]
    assert cfg_label("# Camera calibration TAKI_2026-10-18_HADI1 (calibrated 2026-10-18)", "x.cfg") == \
        "TAKI_2026-10-18_HADI1"
    assert cfg_label("", "2PORT_2026-10-18_HADI1.cfg") == "2PORT_2026-10-18_HADI1"
    assert cfg_role("# BASIR Station: serial HIL config, made from serial_hil_imx_flight.cfg; recorded frames.\n[a]\n") == \
        ("serial_hil", "serial_hil_imx_flight.cfg")
    assert cfg_role("# basir-role: serial-hil\n") == ("serial_hil", None)
    assert cfg_role("[a]\nx = 1 # basir-role: flight\n# basir-role: flight\n") == ("flight", None)
    assert cfg_role("[a]\nx = 1\n") == (None, None)
    assert parse_unit_file("StandardOutput=append:/a/b.log\n")["StandardOutputPath"] == "/a/b.log"

    def mk(spec):          # (minutes, speed, shaking, altitude) stretches at 1 Hz
        out, t = [], 1000.0
        for mins, sp, shake, alt in spec:
            for i in range(int(mins * 60)):
                out.append((t, sp, 9.8 + (1.5 * math.sin(i) if shake else 0.0), alt))
                t += 1
        return out

    w, vib = flight_window(mk([(4, 0.0, False, 1500.0), (10, 40.0, True, 1900.0), (3, 0.0, False, 1500.0)]))
    assert w and w["basis"] == "nav" and 230 <= w["takeoff_s"] <= 250 and 590 <= w["flight_s"] <= 610, w
    w, vib = flight_window(mk([(10, 60.0, True, 1609.0)]))       # INS drift on a bench: fast, never climbs
    assert w is None and vib >= 500, (w, vib)
    w, vib = flight_window(mk([(5, None, False, None), (12, None, True, None), (3, None, False, None)]))
    assert w and w["basis"] == "imu" and 290 <= w["takeoff_s"] <= 310, w
    w, vib = flight_window(mk([(2, 0.0, True, 1500.0), (3, 0.0, False, 1500.0)]))   # a run-up
    assert w is None, w
    assert flight_window([]) == (None, 0.0)
    print("selftest ok")


def main(argv=None):
    global ROOT, DEEP, DEADLINE
    ap = argparse.ArgumentParser(prog="basir_probe", add_help=True)
    ap.add_argument("--sections", default="identity,health,services,processes")
    ap.add_argument("--deep", action="store_true")
    ap.add_argument("--config", action="append", default=[])
    ap.add_argument("--analyze-run", action="append", default=[])
    ap.add_argument("--coverage", action="append", default=[])
    ap.add_argument("--tiles-root", default="")
    ap.add_argument("--dem-path", default="")
    ap.add_argument("--log", action="append", default=[])
    ap.add_argument("--log-lines", type=int, default=200)
    ap.add_argument("--file", action="append", default=[])
    ap.add_argument("--size", action="append", default=[])
    ap.add_argument("--stat", action="append", default=[])
    ap.add_argument("--hil-dataset", action="append", default=[])
    ap.add_argument("--budget-s", type=float, default=40.0)
    ap.add_argument("--root", default="")
    ap.add_argument("--selftest", action="store_true")
    a = ap.parse_args(argv)
    if a.selftest:
        selftest()
        return 0
    ROOT = os.path.realpath(a.root) if a.root else ""
    DEEP = a.deep
    DEADLINE = time.monotonic() + max(1.0, a.budget_s)
    t0 = time.monotonic()
    want = [s.strip() for s in a.sections.split(",") if s.strip()]
    rep = {"schema": SCHEMA, "probe_version": PROBE_VERSION, "sections": want, "deep": DEEP,
           "errors": {}}

    def section(name, fn, *args):
        try:
            rep[name] = fn(*args)
        except Exception as e:  # one broken section must not hide the others
            rep["errors"][name] = "%s: %s" % (type(e).__name__, str(e)[:300])
            rep[name] = None

    need_units = any(s in want for s in ("services", "builds", "data", "runs", "runtime", "hil_datasets"))
    for name, fn in (("identity", identity), ("health", health), ("processes", processes),
                     ("devices", devices)):
        if name in want:
            section(name, fn)
    if need_units:
        section("services", services)
    units = (rep.get("services") or {}).get("units", [])
    if any(s in want for s in ("builds", "data", "runs", "hil_datasets")):
        section("builds", builds, units)
    if "runtime" in want:
        section("runtime", runtime, (rep.get("services") or {}).get("units", []))
        section("logger", logger_runtime, (rep.get("services") or {}).get("units", []),
                (rep.get("identity") or {}).get("home") or who()[1])
    if "data" in want:
        section("data", data, rep.get("builds"))
    if "runs" in want:
        home = (rep.get("identity") or {}).get("home") or who()[1]
        section("runs", list_runs, rep.get("builds"), home)
    if "hil_datasets" in want:
        home = (rep.get("identity") or {}).get("home") or who()[1]
        dr = rep.get("data") if "data" in want else data(rep.get("builds"))
        rr = rep.get("runs") if "runs" in want else list_runs(rep.get("builds"), home)
        section("hil_datasets", hil_datasets, rep.get("builds"), dr, rr, set(p.rstrip("/") for p in a.hil_dataset))
    for name in ("services", "builds"):
        if name not in want and name in rep and name not in rep["errors"]:
            del rep[name]
    if a.config:
        rep["configs"] = []
        for p in a.config:
            base = os.path.dirname(os.path.dirname(p)) if os.path.basename(os.path.dirname(p)) == "config" \
                else os.path.dirname(p)
            try:
                rep["configs"].append(config_summary(p, base, full=True))
            except Exception as e:
                rep["configs"].append({"path": p, "error": "%s: %s" % (type(e).__name__, str(e)[:200])})
    if a.analyze_run:
        rep["analysis"] = []
        for d in a.analyze_run:
            try:
                rep["analysis"].append(analyze_run(d))
            except Exception as e:
                rep["analysis"].append({"path": d, "error": "%s: %s" % (type(e).__name__, str(e)[:200])})
    if a.coverage:
        rep["coverage"] = []
        for d in a.coverage:
            try:
                rep["coverage"].append(coverage(d, a.tiles_root, a.dem_path))
            except Exception as e:
                rep["coverage"].append({"path": d, "error": "%s: %s" % (type(e).__name__, str(e)[:200])})
    if a.log:
        rep["logs"] = [tail_lines(p, max(1, min(a.log_lines, 5000))) or {"path": p, "error": "unreadable"}
                       for p in a.log]
    if a.file:
        rep["files"] = [read_file_entry(p) for p in a.file]
    if a.size:
        rep["sizes"] = [dir_size(p) for p in a.size]
    if a.stat:
        rep["stats"] = [path_stat(p) for p in a.stat]
    rep["elapsed_ms"] = int((time.monotonic() - t0) * 1000)
    rep["truncated"] = not time_left()
    out = json.dumps(clean(rep), separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    sys.stdout.buffer.write(out.encode("utf-8"))
    sys.stdout.buffer.write(b"\n")
    sys.stdout.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
