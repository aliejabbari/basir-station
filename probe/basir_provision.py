#!/usr/bin/env python3
"""BASIR Station: setting up a freshly flashed board, the board's side.

    basir_provision.py camera                  read-only: L4T, the NVIDIA GStreamer plugins, nvargus-daemon (JSON)
    basir_provision.py debcheck DEB            read-only: a .deb's fields and whether the board has its Depends
    basir_provision.py tools                   read-only: cmake in ~/tools, compilers, CUDA trees, clock, disk
    basir_provision.py blobs ROOT              read-only: git blob ids of the files named on stdin (JSON list)
    basir_provision.py texts ROOT              read-only: small files named on stdin, base64 with md5
    basir_provision.py stat                    read-only: which of the paths on stdin exist (and what they are)
    basir_provision.py cmakecache FILE         read-only: a CMakeCache.txt as key -> value
    basir_provision.py build SPEC              builds a BASIR commit next to the running build (see build())
    basir_provision.py switch                  points ~/Desktop/moj/Basir_HIL at another build (spec on stdin)
    basir_provision.py exe PID                 read-only: the program a process runs (/proc/PID/exe)
    basir_provision.py leftovers HOME          read-only: .prev_* folders and unit-file copies a restore left
    basir_provision.py owners USER PATH...     read-only: which of these folders hold files not owned by USER
    basir_provision.py capture OUT             one frame from the camera through nvarguscamerasrc into OUT (JPEG)

Everything runs as the login user; what needs root (dpkg -i, systemctl, chown) the Station runs with sudo,
separately. Nothing here deletes anything. Python 3.6 and newer, standard library only.
"""

import base64
import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time

# tests read the board's fixed files under this folder (like the probe's --root); never set on a board
ROOT = os.environ.get("BASIR_PROVISION_ROOT", "").rstrip("/")
GST_DIR = "/usr/lib/aarch64-linux-gnu/gstreamer-1.0"
PLUGIN_FILES = {"nvarguscamerasrc": "libgstnvarguscamerasrc.so", "nvvidconv": "libgstnvvidconv.so"}
EXCLUDE_TOP = ("build", "build_try", "run_outputs")


def out(obj):
    sys.stdout.write(json.dumps(obj))
    sys.stdout.flush()


def run(argv, timeout=60, env=None, cwd=None):
    """(exit code, stdout, stderr); (None, '', why) when it cannot run."""
    try:
        p = subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout, env=env, cwd=cwd)
        return p.returncode, p.stdout.decode("utf-8", "replace"), p.stderr.decode("utf-8", "replace")
    except (OSError, subprocess.SubprocessError) as e:
        return None, "", str(e)


def read_text(path, limit=1 << 20):
    try:
        with open(path, "rb") as fh:
            return fh.read(limit).decode("utf-8", "replace")
    except (IOError, OSError):
        return None


def parse_l4t(text):
    """'# R36 (release), REVISION: 4.3, GCID: ...' -> '36.4.3' (the same rule as the probe)."""
    if not text:
        return None
    m = re.search(r"R(\d+)\s*\(release\),\s*REVISION:\s*([0-9.]+)", text)
    return "%s.%s" % (m.group(1), m.group(2).rstrip(".")) if m else None


def first_line(s):
    for line in (s or "").splitlines():
        if line.strip():
            return line.strip()
    return None


# ------------------------------------------------------------------------------------------------
# packages
# ------------------------------------------------------------------------------------------------

def installed_version(pkg):
    """The installed version of a package, or None."""
    rc, o, _ = run(["dpkg-query", "-W", "-f", "${Status}\t${Version}\n", pkg], timeout=30)
    if rc != 0:
        return None
    for line in o.splitlines():
        st, _, ver = line.partition("\t")
        if st.strip().endswith(" installed"):
            return ver.strip()
    return None


def provided_by_installed(name):
    """A virtual package an installed package Provides: the providing package and its version."""
    rc, o, _ = run(["dpkg-query", "-W", "-f", "${Status}\t${Package}\t${Version}\t${Provides}\n"], timeout=60)
    if rc != 0:
        return None
    for line in o.splitlines():
        parts = line.split("\t")
        if len(parts) < 4 or not parts[0].strip().endswith(" installed"):
            continue
        for p in parts[3].split(","):
            if p.strip().split(" ")[0] == name:
                return parts[1], parts[2]
    return None


def parse_fields(text):
    """Debian control fields; continuation lines (leading space) belong to the field before."""
    fields = {}
    key = None
    for line in text.splitlines():
        if line[:1] in (" ", "\t") and key:
            fields[key] += " " + line.strip()
        elif ":" in line:
            key, _, v = line.partition(":")
            key = key.strip()
            fields[key] = v.strip()
    return fields


DEP = re.compile(r"^\s*([A-Za-z0-9.+-]+)(?::[a-z0-9]+)?\s*(?:\(\s*(<<|<=|=|>=|>>|<|>)\s*([^)\s]+)\s*\))?\s*(?:\[[^]]*\])?\s*$")


def parse_depends(text):
    """'a (>= 1), b | c' -> [[('a', '>=', '1')], [('b', None, None), ('c', None, None)]]."""
    groups = []
    for g in (text or "").split(","):
        if not g.strip():
            continue
        alts = []
        for a in g.split("|"):
            m = DEP.match(a)
            if m:
                alts.append((m.group(1), m.group(2), m.group(3)))
            else:
                alts.append((a.strip(), "?", None))
        groups.append(alts)
    return groups


def version_ok(have, op, want):
    if not op:
        return True
    op = {"<": "<=", ">": ">="}.get(op, op)
    names = {"<<": "lt", "<=": "le", "=": "eq", ">=": "ge", ">>": "gt"}
    if op not in names:
        return False
    rc, _, _ = run(["dpkg", "--compare-versions", have, names[op], want], timeout=20)
    return rc == 0


def debcheck(deb):
    rc, o, e = run(["dpkg-deb", "-f", deb], timeout=60)
    if rc != 0:
        return {"ok": False, "error": "dpkg-deb: " + (e.strip() or "cannot read the package")[-300:]}
    f = parse_fields(o)
    rc, arch, _ = run(["dpkg", "--print-architecture"], timeout=20)
    board_arch = arch.strip() if rc == 0 else None
    deps = []
    missing = []
    for field in ("Pre-Depends", "Depends"):
        for alts in parse_depends(f.get(field, "")):
            text = " | ".join(n + (" (%s %s)" % (op, v) if op and v else "") for n, op, v in alts)
            have = None
            ok = False
            for name, op, want in alts:
                ver = installed_version(name)
                if ver is None and not op:
                    prov = provided_by_installed(name)
                    if prov:
                        have = "%s %s" % prov
                        ok = True
                        break
                if ver is not None:
                    have = "%s %s" % (name, ver)
                    if version_ok(ver, op, want):
                        ok = True
                        break
            deps.append({"text": text, "ok": ok, "have": have, "field": field})
            if not ok:
                missing.append(text)
    arch_ok = f.get("Architecture") in (board_arch, "all") if board_arch else True
    return {"ok": not missing and arch_ok, "package": f.get("Package"), "version": f.get("Version"),
            "arch": f.get("Architecture"), "board_arch": board_arch, "arch_ok": arch_ok,
            "installed": installed_version(f.get("Package") or "") if f.get("Package") else None,
            "depends": deps, "missing": missing}


def camera():
    l4t = parse_l4t(read_text(ROOT + "/etc/nv_tegra_release", 4096))
    inspect = shutil.which("gst-inspect-1.0")
    elements = {}
    for el in PLUGIN_FILES:
        if inspect:
            rc, _, _ = run([inspect, el], timeout=60)
            elements[el] = rc == 0
        else:
            elements[el] = False
    files = {el: os.path.isfile(ROOT + os.path.join(GST_DIR, f)) for el, f in PLUGIN_FILES.items()}
    rc, a, _ = run(["systemctl", "is-active", "nvargus-daemon.service"], timeout=20)
    rc2, en, _ = run(["systemctl", "is-enabled", "nvargus-daemon.service"], timeout=20)
    rca, arch, _ = run(["dpkg", "--print-architecture"], timeout=20)
    video = sorted(glob.glob(ROOT + "/dev/video*"))
    sensor = None
    for v in video:
        n = read_text(ROOT + "/sys/class/video4linux/%s/name" % os.path.basename(v), 256)
        if n and "imx296" in n.lower():
            sensor = n.strip()
    return {"ok": True, "l4t": l4t, "arch": arch.strip() if rca == 0 else None, "gst_inspect": bool(inspect),
            "plugin_version": installed_version("nvidia-l4t-gstreamer"),
            "core_version": installed_version("nvidia-l4t-core"),
            "camera_version": installed_version("nvidia-l4t-camera"),
            "elements": elements, "plugin_files": files,
            "nvargus_active": a.strip() if a else None, "nvargus_enabled": en.strip() if en else None,
            "nvargus_installed": os.path.exists(ROOT + "/usr/sbin/nvargus-daemon"),
            "video": [v[len(ROOT):] for v in video], "sensor": sensor}


# ------------------------------------------------------------------------------------------------
# build tools
# ------------------------------------------------------------------------------------------------

def tool_version(argv):
    exe = shutil.which(argv[0]) if os.sep not in argv[0] else (argv[0] if os.access(argv[0], os.X_OK) else None)
    if not exe:
        return None
    rc, o, e = run([exe] + argv[1:], timeout=30)
    return first_line(o or e) if rc == 0 else None


def tools(home):
    cmakes = []
    for c in sorted(glob.glob(os.path.join(home, "tools", "cmake-*", "bin", "cmake"))):
        v = tool_version([c, "--version"])
        cmakes.append({"path": c, "version": v, "ok": v is not None})
    nvcc = []
    pats = [os.path.join(home, "hil_bench", "trt", "*", "bin", "nvcc"), os.path.join(home, "hil_bench", "trt", "*", "*", "bin", "nvcc"),
            os.path.join(home, "hil_bench", "trt", "bin", "nvcc"), "/usr/local/cuda*/bin/nvcc"]
    for p in pats:
        for n in sorted(glob.glob(p)):
            if os.access(n, os.X_OK) and n not in nvcc:
                nvcc.append(n)
    try:
        sv = os.statvfs(home)
        free = sv.f_bavail * sv.f_frsize
    except OSError:
        free = None
    have = {}
    for t in ("gcc", "g++", "make", "git", "rsync", "zstd", "tar", "sha256sum", "dpkg"):
        have[t] = shutil.which(t) is not None
    return {"ok": True, "home": home, "cmake": cmakes, "nvcc": nvcc, "have": have,
            "gcc": tool_version(["gcc", "--version"]), "make": tool_version(["make", "--version"]),
            "time_unix": time.time(), "free": free, "cpus": os.cpu_count()}


# ------------------------------------------------------------------------------------------------
# files
# ------------------------------------------------------------------------------------------------

def blob_id(path):
    """The id git gives this file's content (a symlink: its target), or None."""
    try:
        if os.path.islink(path):
            data = os.readlink(path).encode("utf-8", "surrogateescape")
        elif os.path.isfile(path):
            with open(path, "rb") as fh:
                data = fh.read()
        else:
            return None
    except OSError:
        return None
    h = hashlib.sha1()
    h.update(b"blob %d\0" % len(data))
    h.update(data)
    return h.hexdigest()


def safe_rel(rel):
    return bool(rel) and not rel.startswith("/") and ".." not in rel.split("/")


def blobs(root, rels):
    return {"ok": True, "blobs": {r: (blob_id(os.path.join(root, r)) if safe_rel(r) else None) for r in rels}}


def texts(root, rels, limit=1 << 20):
    files = {}
    for r in rels:
        if not safe_rel(r):
            continue
        p = os.path.join(root, r)
        try:
            if not os.path.isfile(p) or os.path.getsize(p) > limit:
                files[r] = None
                continue
            with open(p, "rb") as fh:
                data = fh.read()
        except OSError:
            files[r] = None
            continue
        files[r] = {"b64": base64.b64encode(data).decode("ascii"), "md5": hashlib.md5(data).hexdigest(), "size": len(data)}
    return {"ok": True, "files": files}


def stat_paths(paths):
    res = {}
    for p in paths:
        if not isinstance(p, str) or not p.startswith("/"):
            continue
        if os.path.isdir(p):
            res[p] = "dir"
        elif os.path.isfile(p):
            res[p] = "file"
        elif os.path.lexists(p):
            res[p] = "other"
        else:
            res[p] = None
    return {"ok": True, "paths": res}


def cmakecache(path):
    t = read_text(path, 8 << 20)
    if t is None:
        return {"ok": False, "error": "no CMakeCache.txt at " + path}
    kv = {}
    types = {}
    for line in t.splitlines():
        if not line or line.startswith(("#", "//")):
            continue
        m = re.match(r"^([^:=]+)(?::([A-Z_]+))?=(.*)$", line)
        if m:
            kv[m.group(1)] = m.group(3)
            if m.group(2):
                types[m.group(1)] = m.group(2)
    return {"ok": True, "kv": kv, "types": types}


# ------------------------------------------------------------------------------------------------
# build
# ------------------------------------------------------------------------------------------------

class Fail(Exception):
    pass


def say(line):
    sys.stdout.write(line + "\n")
    sys.stdout.flush()


# what a config folder holds besides configs: copies and the folders of earlier deletions (set aside, not copied)
CONFIG_JUNK = ("config/.deleted_*", "config/*.bak", "config/*.orig", "config/*.cfg.*")


def copy_tree_except(src, dst, junk=()):
    """src/ into dst/ except the build outputs (the top-level build, build_try, run_outputs) and `junk`."""
    if shutil.which("rsync"):
        argv = ["rsync", "-a"] + ["--exclude=/%s" % e for e in EXCLUDE_TOP + tuple(junk)] + [src.rstrip("/") + "/", dst.rstrip("/") + "/"]
        p = subprocess.run(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if p.returncode != 0:
            raise Fail("rsync: " + p.stdout.decode("utf-8", "replace").strip()[-400:])
        return "rsync"
    excl = ["--exclude=./%s" % e for e in EXCLUDE_TOP + tuple(junk)]
    tar1 = subprocess.Popen(["tar", "-C", src, "-cf", "-"] + excl + ["."], stdout=subprocess.PIPE)
    tar2 = subprocess.run(["tar", "-C", dst, "-xpf", "-"], stdin=tar1.stdout, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    tar1.stdout.close()
    if tar1.wait() != 0 or tar2.returncode != 0:
        raise Fail("tar copy: " + tar2.stdout.decode("utf-8", "replace").strip()[-400:])
    return "tar"


def stream(argv, env=None, cwd=None, prefix=""):
    """Run a command, its output line by line into the log; its exit code."""
    p = subprocess.Popen(argv, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env, cwd=cwd)
    for raw in iter(p.stdout.readline, b""):
        say(prefix + raw.decode("utf-8", "replace").rstrip("\n"))
    return p.wait()


def md5_file(path):
    h = hashlib.md5()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_atomic(path, data, mode=None):
    d = os.path.dirname(path)
    if d and not os.path.isdir(d):
        os.makedirs(d)
    tmp = os.path.join(d, ".%s.station-tmp" % os.path.basename(path))
    with open(tmp, "wb") as fh:
        fh.write(data)
        fh.flush()
        os.fsync(fh.fileno())
    if mode is not None:
        os.chmod(tmp, mode)
    os.replace(tmp, path)


def build(spec_path):
    """Build one BASIR commit next to the running build, as it was done by hand on the first A603:
    the running build's folder copied without its outputs, the commit's tree over it, the Jetson
    CMakeLists, DEPLOYED_COMMIT, the board's own files carried over (merged where git changed them
    too), CMake with the running build's cache values, GDAL checked in the flags, make in the
    background, the self-tests. The progress is `== step N/M: label` lines; the result goes to
    spec["status"] as JSON."""
    with open(spec_path) as fh:
        spec = json.load(fh)
    status = {"ok": False, "started_unix": time.time(), "error": None, "cache_diff": [], "selftests": [], "flags": []}
    first = int(spec.get("first_step", 1))
    total = int(spec.get("total", first + 7))
    labels = ["prepare", "source", "carry", "configure", "check", "compile", "selftest", "binary"]
    n = [first - 1]

    def step(key):
        n[0] += 1
        say("== step %d/%d: %s" % (n[0], total, spec.get("labels", {}).get(key, key)))

    new = spec["new_dir"].rstrip("/")
    old = (spec.get("old_dir") or "").rstrip("/") or None
    parent = os.path.dirname(new)
    try:
        # 1. the new folder: the running build without its outputs
        step("prepare")
        if os.path.lexists(new):
            aside = "%s.prev_%s" % (new, spec.get("stamp") or int(time.time()))
            k = 1
            while os.path.lexists(aside):
                k += 1
                aside = "%s.prev_%s_%d" % (new, spec.get("stamp") or int(time.time()), k)
            if os.path.realpath(os.path.join(parent, spec.get("link") or "Basir_HIL")) == os.path.realpath(new):
                raise Fail("%s is the build the service runs; it is not replaced" % new)
            os.rename(new, aside)
            say("  an earlier %s was kept as %s" % (os.path.basename(new), os.path.basename(aside)))
        os.makedirs(new)
        if old:
            how = copy_tree_except(old, new, CONFIG_JUNK if spec.get("configs") else ())
            say("  %s copied without build/, build_try/, run_outputs/ (%s)" % (os.path.basename(old), how))
        # 2. the commit's tree over it
        step("source")
        src = spec["source"]
        z = ["-I", "zstd"] if src.endswith(".zst") else (["-z"] if src.endswith(".gz") else [])
        p = subprocess.run(["tar"] + z + ["-xf", src, "-C", parent], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        if p.returncode != 0:
            raise Fail("tar: " + p.stdout.decode("utf-8", "replace").strip()[-400:])
        if not os.path.isfile(os.path.join(new, "CMakeLists.txt")):
            raise Fail("the source has no CMakeLists.txt; is %s the moj/Basir_HIL tree?" % os.path.basename(src))
        # 3. the board's own files
        step("carry")
        for item in spec.get("carry", []):
            rel = item["rel"]
            if not safe_rel(rel) or not old:
                continue
            s, d = os.path.join(old, rel), os.path.join(new, rel)
            if not os.path.lexists(s):
                raise Fail("%s is gone from %s" % (rel, old))
            if item.get("md5") and os.path.isfile(s) and md5_file(s) != item["md5"]:
                raise Fail("%s changed on the board since the plan was made" % rel)
            if os.path.isdir(os.path.dirname(d)) is False:
                os.makedirs(os.path.dirname(d))
            if os.path.lexists(d):
                os.remove(d)
            if os.path.islink(s):
                os.symlink(os.readlink(s), d)
            else:
                shutil.copy2(s, d)
            rw = item.get("rewrite")
            if rw and os.path.isfile(d):
                with open(d, "rb") as fh:
                    data = fh.read()
                lines = data.split(b"\n")
                a, b = rw[0].encode(), rw[1].encode()
                lines = [l.replace(a, b) if l.lstrip().startswith(b"CONFIG=") else l for l in lines]
                write_atomic(d, b"\n".join(lines), os.stat(s).st_mode & 0o7777)
                say("  %s kept from %s (CONFIG= now in the new build)" % (rel, os.path.basename(old)))
            else:
                say("  %s kept from %s" % (rel, os.path.basename(old)))
        for item in spec.get("merge", []):
            rel = item["rel"]
            if not safe_rel(rel) or not old:
                continue
            s, d = os.path.join(old, rel), os.path.join(new, rel)
            if item.get("board_md5") and md5_file(s) != item["board_md5"]:
                raise Fail("%s changed on the board since the plan was made" % rel)
            write_atomic(d, base64.b64decode(item["content_b64"]), os.stat(s).st_mode & 0o7777)
            say("  %s: the board's file with %s from git" % (rel, ", ".join("[%s]" % x for x in item.get("sections", [])) or "nothing"))
        # the config folder keeps the flight config, the serial-HIL config made from it and the run config; git's
        # other configs and the old build's others are set aside (moved, never deleted)
        cf = spec.get("configs")
        if cf:
            cdir = os.path.join(new, "config")
            keep = set(cf.get("keep", []))
            arch = cf["archive"]
            moved = 0
            for name in sorted(os.listdir(cdir)) if os.path.isdir(cdir) else []:
                if name in keep:
                    continue
                dst = os.path.join(arch, name)
                if os.path.lexists(dst):
                    raise Fail("%s is in the archive already; not overwritten" % dst)
                if not os.path.isdir(arch):
                    os.makedirs(arch)
                os.rename(os.path.join(cdir, name), dst)
                moved += 1
            for w in cf.get("write", []):
                if safe_rel(w["rel"]):
                    write_atomic(os.path.join(new, w["rel"]), base64.b64decode(w["content_b64"]), 0o644)
                    say("  %s made from the flight config (the recording's frames, the live camera off)" % w["rel"])
            left = sorted(os.listdir(cdir)) if os.path.isdir(cdir) else []
            say("  config/: %s; %d set aside in %s" % (", ".join(left) or "-", moved, arch))
        # the Jetson CMakeLists and DEPLOYED_COMMIT last: nothing carried may replace them
        jetson = os.path.join(new, "deploy", "CMakeLists.jetson.txt")
        if os.path.isfile(jetson):
            shutil.copy2(jetson, os.path.join(new, "CMakeLists.txt"))
            say("  deploy/CMakeLists.jetson.txt -> CMakeLists.txt")
        elif spec.get("need_jetson_cmake", True):
            raise Fail("deploy/CMakeLists.jetson.txt is missing; without it REDI and TensorRT drop out of the build")
        c = spec.get("commit") or {}
        write_atomic(os.path.join(new, "DEPLOYED_COMMIT"), ("%s\n" % c.get("commit", "")).encode())
        say("  DEPLOYED_COMMIT %s" % c.get("commit", ""))
        # 4. CMake with the running build's cache values
        step("configure")
        bdir = os.path.join(new, "build")
        os.makedirs(bdir, exist_ok=True)
        env = dict(os.environ)
        if spec.get("cuda_bin"):
            env["PATH"] = spec["cuda_bin"] + os.pathsep + env.get("PATH", "")
        argv = [spec["cmake"], "-S", new, "-B", bdir] + list(spec.get("cmake_args", []))
        say("  " + " ".join(argv))
        rc = stream(argv, env=env, prefix="  ")
        if rc != 0:
            raise Fail("cmake exited with %s" % rc)
        # 5. the cache as asked, GDAL in the flags
        step("check")
        cache = cmakecache(os.path.join(bdir, "CMakeCache.txt")).get("kv", {})
        bad = []
        for k, want in sorted((spec.get("expect_cache") or {}).items()):
            got = cache.get(k)
            if got != want:
                status["cache_diff"].append({"key": k, "old": want, "new": got})
                say("  cache %s: %s -> %s" % (k, want, got))
                if k.startswith("BASIR_ENABLE_"):
                    bad.append(k)
        if bad:
            raise Fail("the new build would differ in %s; see the log" % ", ".join(bad))
        flags = read_text(os.path.join(bdir, "CMakeFiles", "basir_lib.dir", "flags.make"), 4 << 20) or ""
        status["flags"] = sorted(set(re.findall(r"-D(BASIR_HAS_[A-Z0-9_]+)=1", flags)))
        say("  flags: %s" % (" ".join(status["flags"]) or "-"))
        for need in spec.get("need_flags", ["BASIR_HAS_GDAL"]):
            if need not in status["flags"]:
                raise Fail("-D%s=1 is not in build/CMakeFiles/basir_lib.dir/flags.make: the build would run without it" % need)
        # 6. make, in the background of the board
        step("compile")
        t0 = time.time()
        rc = stream(["make", "-C", bdir, "-j%d" % int(spec.get("jobs", 5))], env=env, prefix="")
        if rc != 0:
            raise Fail("make exited with %s" % rc)
        say("  compiled in %.0f s" % (time.time() - t0))
        # 7. the self-tests that exist
        step("selftest")
        for t in spec.get("selftests", []):
            exe = os.path.join(bdir, t["binary"])
            if not os.access(exe, os.X_OK):
                continue
            ld = env.get("LD_LIBRARY_PATH", "")
            env2 = dict(env)
            if spec.get("ld_library_path"):
                env2["LD_LIBRARY_PATH"] = spec["ld_library_path"] + (os.pathsep + ld if ld else "")
            try:
                p = subprocess.run([exe] + list(t.get("args", [])), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180, env=env2, cwd=new)
                rc, text = p.returncode, p.stdout.decode("utf-8", "replace")
            except subprocess.TimeoutExpired:
                rc, text = None, "timed out"
            for line in text.strip().splitlines()[-6:]:
                say("  " + line)
            status["selftests"].append({"binary": t["binary"], "ok": rc == 0, "exit": rc})
            if rc != 0:
                raise Fail("%s %s failed (exit %s)" % (t["binary"], " ".join(t.get("args", [])), rc))
            say("  %s %s: ok" % (t["binary"], " ".join(t.get("args", []))))
        # 8. the binary is new
        step("binary")
        exe = os.path.join(bdir, "basir")
        if not os.access(exe, os.X_OK):
            raise Fail("build/basir was not made")
        st = os.stat(exe)
        if st.st_mtime < status["started_unix"] - 5:
            raise Fail("build/basir is older than this build (the board's clock?)")
        status["binary"] = {"path": exe, "size": st.st_size, "mtime": st.st_mtime}
        say("  build/basir %d bytes" % st.st_size)
        status["ok"] = True
        say("== built")
    except Fail as e:
        status["error"] = str(e)
        say("ERROR: %s" % e)
        say("== failed at step %d/%d: %s" % (n[0], total, e))
    except Exception as e:  # anything else is reported, not hidden
        status["error"] = "%s: %s" % (type(e).__name__, e)
        say("ERROR: %s" % status["error"])
        say("== failed at step %d/%d: %s" % (n[0], total, status["error"]))
    status["ended_unix"] = time.time()
    if spec.get("status"):
        write_atomic(spec["status"], json.dumps(status).encode())
    return status


# ------------------------------------------------------------------------------------------------
# switching the active build
# ------------------------------------------------------------------------------------------------

def switch(spec):
    """Point <moj>/<link> at <target>, atomically, after making the log files the units append to.

    systemd opens `StandardOutput=append:` files itself, as root, before the run script starts, so a missing
    file would be root's and the script's own `>>` into it would fail; they are made here as the user, empty,
    through a temporary file and a rename."""
    moj = spec["moj"].rstrip("/")
    link = os.path.join(moj, spec.get("link", "Basir_HIL"))
    target = spec["target"]
    if os.sep in target or target in (".", ".."):
        return {"ok": False, "error": "the target must be a folder next to the link"}
    tdir = os.path.join(moj, target)
    if not os.access(os.path.join(tdir, "build", "basir"), os.X_OK):
        return {"ok": False, "error": "%s has no executable build/basir" % target}
    if os.path.lexists(link) and not os.path.islink(link):
        return {"ok": False, "error": "%s is a real folder, not a link; refusing to replace it" % link}
    made, kept, not_owned = [], [], []
    for rel in spec.get("logs", []):
        if not safe_rel(rel):
            continue
        p = os.path.join(tdir, rel)
        d = os.path.dirname(p)
        os.makedirs(d, exist_ok=True)
        if os.path.lexists(p):
            if not os.access(p, os.W_OK):
                not_owned.append(p)
            else:
                kept.append(rel)
            continue
        tmp = os.path.join(d, ".%s.station-new" % os.path.basename(p))
        with open(tmp, "wb"):
            pass
        os.chmod(tmp, 0o644)
        os.replace(tmp, p)
        made.append(rel)
    old = os.readlink(link) if os.path.islink(link) else ""
    tmp = link + ".station-new"
    if os.path.lexists(tmp):
        os.unlink(tmp)
    os.symlink(target, tmp)
    os.replace(tmp, link)
    hist = os.path.join(moj, spec.get("history", "basir_symlink_history.txt"))
    with open(hist, "a") as fh:
        fh.write("%s %s -> %s (BASIR Station%s)\n" % (time.strftime("%Y-%m-%d %H:%M:%S"), old or "-", target,
                                                       ": " + spec["note"] if spec.get("note") else ""))
    return {"ok": True, "from": old, "to": target, "made": made, "kept": kept, "not_owned": not_owned}


def exe_of(pid):
    try:
        return {"ok": True, "pid": int(pid), "exe": os.readlink("/proc/%d/exe" % int(pid))}
    except OSError as e:
        return {"ok": False, "pid": int(pid), "error": e.strerror or str(e), "denied": e.errno in (1, 13)}


# ------------------------------------------------------------------------------------------------
# what a restore leaves behind, folders not the user's
# ------------------------------------------------------------------------------------------------

def du(path, deadline):
    total = 0
    n = 0
    for root, dirs, files in os.walk(path):
        for f in files + dirs:
            try:
                total += os.lstat(os.path.join(root, f)).st_blocks * 512
            except OSError:
                pass
            n += 1
        if time.time() > deadline:
            return total, n, True
    return total, n, False


def leftovers(home):
    deadline = time.time() + 60
    places = [home, os.path.join(home, "Desktop", "moj")]
    for m in glob.glob(os.path.join(home, "*", "moj")):
        if m not in places:
            places.append(m)
    found = []
    for d in places:
        try:
            names = sorted(os.listdir(d))
        except OSError:
            continue
        for name in names:
            if ".prev_" not in name:
                continue
            p = os.path.join(d, name)
            if os.path.islink(p):
                continue
            if os.path.isdir(p):
                size, n, cut = du(p, deadline)
            else:
                try:
                    size, n, cut = os.lstat(p).st_size, 1, False
                except OSError:
                    continue
            found.append({"path": p, "kind": "folder" if os.path.isdir(p) else "file", "bytes": size, "entries": n, "partial": cut})
    units = []
    for p in sorted(glob.glob("/etc/systemd/system/*.basir-*")):
        try:
            units.append({"path": p, "kind": "unit_copy", "bytes": os.lstat(p).st_size, "entries": 1, "partial": False})
        except OSError:
            pass
    return {"ok": True, "items": found + units}


def owners(user, paths):
    import pwd
    try:
        uid = pwd.getpwnam(user).pw_uid
    except KeyError:
        return {"ok": False, "error": "no user " + user}
    res = []
    deadline = time.time() + 60
    for p in paths:
        if not p.startswith("/") or not os.path.isdir(p) or os.path.islink(p):
            continue
        try:
            top = os.lstat(p).st_uid
        except OSError:
            continue
        others = 0 if top == uid else 1
        example = None if top == uid else p
        for root, dirs, files in os.walk(p):
            for f in dirs + files:
                q = os.path.join(root, f)
                try:
                    if os.lstat(q).st_uid != uid:
                        others += 1
                        example = example or q
                except OSError:
                    pass
            if time.time() > deadline or others > 1000:
                break
        if others:
            res.append({"path": p, "owner_uid": top, "others": others, "example": example})
    return {"ok": True, "uid": uid, "not_owned": res}


def capture(out_path, sensor=0, timeout=40):
    """One JPEG from the camera through Argus (nvarguscamerasrc -> nvvidconv -> jpegenc)."""
    gst = shutil.which("gst-launch-1.0")
    if not gst:
        return {"ok": False, "error": "gst-launch-1.0 is not installed"}
    try:
        os.remove(out_path)
    except OSError:
        pass
    argv = [gst, "-q", "-e", "nvarguscamerasrc", "sensor-id=%d" % int(sensor), "num-buffers=12", "!",
            "video/x-raw(memory:NVMM)", "!", "nvvidconv", "!", "video/x-raw,format=I420", "!",
            "jpegenc", "!", "multifilesink", "location=" + out_path + ".%02d"]
    rc, o, e = run(argv, timeout=timeout)
    frames = sorted(glob.glob(out_path + ".*"))
    if rc != 0 or not frames:
        return {"ok": False, "error": (e or o).strip()[-600:] or "no frame (exit %s)" % rc, "exit": rc}
    best = frames[-1]
    shutil.move(best, out_path)
    for f in frames[:-1]:
        try:
            os.remove(f)
        except OSError:
            pass
    return {"ok": True, "path": out_path, "bytes": os.path.getsize(out_path), "frames": len(frames)}


def main(argv):
    if not argv:
        out({"ok": False, "error": "usage: see the docstring"})
        return 2
    cmd, args = argv[0], argv[1:]
    if cmd == "camera":
        r = camera()
    elif cmd == "debcheck" and args:
        r = debcheck(args[0])
    elif cmd == "tools":
        r = tools(args[0] if args else os.path.expanduser("~"))
    elif cmd in ("blobs", "texts") and args:
        rels = json.loads(sys.stdin.read() or "[]")
        r = blobs(args[0], rels) if cmd == "blobs" else texts(args[0], rels)
    elif cmd == "stat":
        r = stat_paths(json.loads(sys.stdin.read() or "[]"))
    elif cmd == "cmakecache" and args:
        r = cmakecache(args[0])
    elif cmd == "build" and args:
        r = build(args[0])
        return 0 if r.get("ok") else 1
    elif cmd == "switch":
        r = switch(json.loads(sys.stdin.read() or "{}"))
    elif cmd == "exe" and args:
        r = exe_of(args[0])
    elif cmd == "leftovers":
        r = leftovers(args[0] if args else os.path.expanduser("~"))
    elif cmd == "owners" and args:
        r = owners(args[0], args[1:])
    elif cmd == "capture" and args:
        r = capture(args[0], int(args[1]) if len(args) > 1 else 0)
    else:
        r = {"ok": False, "error": "unknown command " + cmd}
    out(r)
    return 0 if r.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
