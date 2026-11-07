#!/usr/bin/env python3
"""BASIR Station: restoring BASIR on a board from a full software copy (a .tar.zst made from /).

    basir_restore.py list   ARCHIVE                read-only: what the archive holds (JSON)
    basir_restore.py aside  ARCHIVE ROOT STAMP     keep what the archive would replace, as <name>.prev_<STAMP>
    basir_restore.py verify ARCHIVE ROOT           read-only: every file of the archive is on disk at its size

The archive is read with `tar -I zstd -tv`; the extraction itself runs as root from the Station
(`tar -I zstd -xpf`). Entries the Station never restores (the old root agent, unit links that would
start things at boot) are skipped by `list` and `verify` the same way the extraction skips them.
Python 3.6 and newer, standard library only.
"""

import fnmatch
import json
import os
import re
import shutil
import subprocess
import sys

# the same patterns the Station passes to tar --exclude
EXCLUDES = [
    "etc/systemd/system/basir-agent.service",
    "opt/basir-agent",
    "opt/basir-agent/*",
    "etc/systemd/system/*.wants/*",
]
# top-level folders under the moj folder or the home folder that are replaced whole (moved aside first)
REPLACED = re.compile(r"^(Basir_HIL_.+|runtime_libs|libs|LoMa|gdal_dev|hil_bench|basir_deploy_.+|tile_loop)$")
LINE = re.compile(r"^(\S{10})\s+(\S+)\s+(\d+)\s+(\d{4}-\d\d-\d\d)\s+(\d\d:\d\d(?::\d\d)?)\s+(.*)$")


ESCAPES = {"\\": "\\", "n": "\n", "t": "\t", "r": "\r", "a": "\a", "b": "\b", "f": "\f", "v": "\v", "?": "?"}


def unescape(s):
    """A name as tar -tv prints it (GNU tar's `escape` quoting: \\\\, \\n, \\ooo for a byte, ...) back to the
    real name; octal escapes are bytes (a UTF-8 name under the C locale), so the result is decoded as the OS does."""
    if "\\" not in s:
        return s
    raw = os.fsencode(s)
    out = bytearray()
    i = 0
    while i < len(raw):
        c = raw[i:i + 1]
        if c == b"\\" and i + 1 < len(raw):
            n = raw[i + 1:i + 2].decode("latin-1")
            if n in ESCAPES:
                out += ESCAPES[n].encode("latin-1")
                i += 2
                continue
            if n in "01234567":
                j = i + 1
                while j < len(raw) and j < i + 4 and raw[j:j + 1].decode("latin-1") in "01234567":
                    j += 1
                out.append(int(raw[i + 1:j], 8) & 0xFF)
                i = j
                continue
        out += c
        i += 1
    return os.fsdecode(bytes(out))


def excluded(name):
    return any(fnmatch.fnmatch(name, p) for p in EXCLUDES)


def entries(archive):
    """(type, size, name, link) for every member, from tar -tv."""
    p = subprocess.Popen(["tar", "-I", "zstd", "-tv", "--numeric-owner", "-f", archive], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    out = []
    for raw in p.stdout:
        line = os.fsdecode(raw).rstrip("\n")
        m = LINE.match(line)
        if not m:
            continue
        perms, _owner, size, _d, _t, rest = m.groups()
        kind = perms[0]
        link = None
        if kind == "l" and " -> " in rest:
            rest, link = rest.split(" -> ", 1)
        elif kind == "h" and " link to " in rest:
            rest, link = rest.split(" link to ", 1)
        name = rest[2:] if rest.startswith("./") else rest
        name = unescape(name.lstrip("/").rstrip("/"))
        if link is not None:
            link = unescape(link)
        if name:
            out.append((kind, int(size), name, link))
    err = p.stderr.read().decode("utf-8", "replace")
    if p.wait() != 0:
        raise SystemExit(json.dumps({"ok": False, "error": "tar: " + err.strip()[-400:]}))
    return out


def summary(archive):
    es = entries(archive)
    users = set()
    builds = []
    units = []
    files = dirs = links = 0
    total = 0
    skipped = 0
    top = set()
    for kind, size, name, _link in es:
        if excluded(name):
            skipped += 1
            continue
        parts = name.split("/")
        if len(parts) >= 2 and parts[0] == "home":
            users.add(parts[1])
        if len(parts) >= 1:
            top.add(parts[0])
        if kind == "-":
            files += 1
            total += size
        elif kind == "d":
            dirs += 1
        else:
            links += 1
        if parts[-1] == "run_basir_hil.sh" and len(parts) >= 3 and parts[-2].startswith("Basir_HIL_"):
            builds.append({"moj": "/" + "/".join(parts[:-2]), "name": parts[-2]})
        if len(parts) == 4 and parts[:3] == ["etc", "systemd", "system"] and parts[3].endswith(".service") and kind != "d":
            units.append(parts[3])
    return {"ok": True, "users": sorted(users), "builds": builds, "units": sorted(units), "files": files, "dirs": dirs,
            "links": links, "bytes": total, "skipped": skipped, "top": sorted(top), "entries": len(es)}


def replaced_tops(archive):
    """The folders the archive replaces whole: Basir_HIL_*, runtime_libs, ... under a home or moj folder."""
    tops = set()
    for _kind, _size, name, _link in entries(archive):
        if excluded(name):
            continue
        parts = name.split("/")
        for i in range(2, len(parts)):
            parent = parts[:i]
            if REPLACED.match(parts[i]) and (len(parent) == 2 and parent[0] == "home" or parent[-1] == "moj"):
                tops.add("/".join(parts[:i + 1]))
                break
    return sorted(tops)


def aside(archive, root, stamp):
    moved = []
    for rel in replaced_tops(archive):
        p = os.path.join(root, rel)
        if os.path.lexists(p):
            dst = p + ".prev_" + stamp
            n = 1
            while os.path.lexists(dst):
                n += 1
                dst = "%s.prev_%s_%d" % (p, stamp, n)
            os.rename(p, dst)
            moved.append(rel)
    # single files the archive overwrites next to the builds are copied, not moved
    copied = []
    for kind, _size, name, _link in entries(archive):
        if kind == "-" and name.endswith("/moj/switch_basir.sh"):
            p = os.path.join(root, name)
            if os.path.isfile(p):
                shutil.copy2(p, p + ".prev_" + stamp)
                copied.append(name)
    return {"ok": True, "moved": moved, "copied": copied}


def parents(archive, root, user):
    """Folders inside home/<user> that hold archive entries but are not entries themselves: tar would create
    the missing ones as root (a fresh board has no ~/Desktop), and the user could then not rename or write
    in them. The Station creates them, or hands them back, as the user before extracting."""
    home = "home/" + user
    names = set()
    dirs = set()
    for _kind, _size, name, _link in entries(archive):
        names.add(name)
        if not name.startswith(home + "/"):
            continue
        d = os.path.dirname(name)
        while d.startswith(home + "/") or d == home:
            dirs.add(d)
            if d == home:
                break
            d = os.path.dirname(d)
    want = sorted((d for d in dirs if d not in names), key=lambda d: (d.count("/"), d))
    out = []
    for d in want:
        p = os.path.join(root, d)
        try:
            st = os.lstat(p)
            if not os.path.isdir(p) or os.path.islink(p):
                continue
            uid = st.st_uid
        except OSError:
            uid = None
        if uid is None or uid != os.getuid():
            out.append(d)
    return {"ok": True, "dirs": out}


def verify(archive, root):
    checked = 0
    missing = []
    mismatch = []
    for kind, size, name, _link in entries(archive):
        if excluded(name):
            continue
        p = os.path.join(root, name)
        checked += 1
        if kind == "d":
            if not os.path.isdir(p):
                missing.append(name)
        elif kind in ("l", "h"):
            if not os.path.lexists(p):
                missing.append(name)
        elif kind == "-":
            try:
                st = os.lstat(p)
            except OSError:
                missing.append(name)
                continue
            if st.st_size != size:
                mismatch.append({"name": name, "want": size, "got": st.st_size})
    return {"ok": not missing and not mismatch, "checked": checked, "missing": len(missing), "mismatched": len(mismatch),
            "first_missing": missing[:20], "first_mismatched": mismatch[:20]}


def main(argv):
    if len(argv) >= 2 and argv[0] == "list":
        r = summary(argv[1])
    elif len(argv) >= 4 and argv[0] == "aside":
        r = aside(argv[1], argv[2], argv[3])
    elif len(argv) >= 4 and argv[0] == "parents":
        r = parents(argv[1], argv[2], argv[3])
    elif len(argv) >= 3 and argv[0] == "verify":
        r = verify(argv[1], argv[2])
    else:
        r = {"ok": False, "error": "usage: list ARCHIVE | parents ARCHIVE ROOT USER | aside ARCHIVE ROOT STAMP | verify ARCHIVE ROOT"}
    sys.stdout.write(json.dumps(r))
    return 0 if r.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
