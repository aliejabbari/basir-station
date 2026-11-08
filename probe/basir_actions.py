#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
BASIR Station actions: the few changes the station makes on a board, each one reversible.

Piped into `python3 -I -B - --request <base64 JSON>` over SSH and run as the login user
(the files it touches belong to that user; anything that needs root is done by the station
with sudo, separately). It prints one JSON result.

Operations (a request is {"ops": [...], "stamp": "20261024-153012"}; they run in order and
stop at the first failure):
  write_file      {path, content_b64, expect_md5, backup_dir?}
                  Keeps a copy as <path>.<stamp>.station.bak (in <backup_dir> when given: a config's
                  copies go to the config archive, so its folder keeps only the configs), refuses if
                  the file is no longer the one the station read (md5), writes a temporary file beside
                  it and renames it over the old one, with the old mode. A symlink is followed: the
                  file it points to is edited, the link stays.
  copy_file       {src, dst}                refuses to overwrite
  switch_symlink  {link, target, history}   points <link> at <target> (a sibling directory
                  holding build/basir), atomically, and appends "<unix> <old> -> <new>" to
                  <history>; refuses if <link> is a real directory
  create_file     {path, content_b64}       a new file (a config the station made); refuses if it exists
  make_dataset    {run}                     <run>/timestamps_hil.txt: the run's frames_log.tsv in the
                  dataset format BASIR's HIL reads (frame_index, image_path, the MOHAJER fields under
                  the names the adapter wants); frames without an image are left out
  append_line     {path, line}              the audit log
  trash_file      {path, dst}               moves a file (a config) into a backup folder (<dst>'s folder,
                  made if missing); refuses to overwrite. Nothing is lost: the file is renamed.
  delete_dir      {path, root, guard_s}     deletes a recording folder for good. Only a real folder (not
                  a link) directly in <root>; refused when anything in its top two levels was written in
                  the last <guard_s> seconds or a process has a file in it open (or works in it).
  archive_move    {path, dst}               moves a file or a folder (a config, a backup, a .deleted_<time>
                  folder) to <dst> (its folder made if missing): a rename, refused when <dst> exists or
                  <path> is gone. How Station sets configs aside and brings them back.
  rmdir_empty     {path}                    removes a folder only if it is empty (an archive brought back
                  whole); a folder that still holds anything stays, and that is not a failure.
Only delete_dir deletes, and only what the operator confirmed. Python 3.6+, standard library only.
"""

import argparse
import base64
import hashlib
import json
import os
import shutil
import sys
import time

ROOT = ""


def P(path):
    return ROOT + path if ROOT and path.startswith("/") else path


def md5_of(path):
    h = hashlib.md5()
    with open(P(path), "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_file(op, stamp):
    path = op["path"]
    real = os.path.realpath(P(path))
    content = base64.b64decode(op["content_b64"])
    if os.path.exists(real):
        want = op.get("expect_md5")
        now = md5_of(real[len(ROOT):] if ROOT else real)
        if want and now != want:
            raise RuntimeError("%s changed on the board since it was read (md5 %s, expected %s)" % (path, now[:8], want[:8]))
        if op.get("backup_dir"):
            bdir = P(op["backup_dir"])
            if not os.path.isdir(bdir):
                os.makedirs(bdir)
            backup = os.path.join(bdir, "%s.%s.station.bak" % (os.path.basename(real), stamp))
        else:
            backup = "%s.%s.station.bak" % (real, stamp)
        shutil.copy2(real, backup)
        mode = os.stat(real).st_mode & 0o7777
    else:
        if op.get("expect_md5"):
            raise RuntimeError("%s no longer exists on the board" % path)
        backup = None
        mode = 0o644
    d = os.path.dirname(real)
    tmp = os.path.join(d, ".%s.station-tmp" % os.path.basename(real))
    with open(tmp, "wb") as fh:
        fh.write(content)
        fh.flush()
        os.fsync(fh.fileno())
    os.chmod(tmp, mode)
    os.replace(tmp, real)
    return {"path": path, "edited": real[len(ROOT):] if ROOT else real,
            "backup": (backup[len(ROOT):] if ROOT and backup else backup),
            "md5": hashlib.md5(content).hexdigest()}


def copy_file(op, stamp):
    src, dst = P(op["src"]), P(op["dst"])
    if os.path.lexists(dst):
        raise RuntimeError("%s already exists; not overwritten" % op["dst"])
    shutil.copy2(src, dst)
    return {"src": op["src"], "dst": op["dst"]}


def switch_symlink(op, stamp):
    link, target = op["link"], op["target"]
    if os.path.sep in target or target in (".", ".."):
        raise RuntimeError("the target must be a sibling directory name, not a path")
    lp = P(link)
    if os.path.lexists(lp) and not os.path.islink(lp):
        raise RuntimeError("%s is a real directory, not a symlink; refusing to replace it" % link)
    parent = os.path.dirname(lp)
    tdir = os.path.join(parent, target)
    if not os.path.isdir(tdir):
        raise RuntimeError("%s does not exist" % target)
    if not os.access(os.path.join(tdir, "build", "basir"), os.X_OK):
        raise RuntimeError("%s has no executable build/basir" % target)
    old = os.readlink(lp) if os.path.islink(lp) else ""
    tmp = lp + ".station-new"
    if os.path.lexists(tmp):
        os.unlink(tmp)          # only ever our own half-made link from an interrupted switch
    os.symlink(target, tmp)
    os.replace(tmp, lp)
    hist = op.get("history")
    if hist:
        with open(P(hist), "a") as fh:
            fh.write("%d %s -> %s (BASIR Station)\n" % (int(time.time()), old, target))
    return {"link": link, "from": old, "to": target}


def create_file(op, stamp):
    path = P(op["path"])
    if os.path.lexists(path):
        raise RuntimeError("%s already exists; not overwritten" % op["path"])
    content = base64.b64decode(op["content_b64"])
    tmp = os.path.join(os.path.dirname(path), ".%s.station-tmp" % os.path.basename(path))
    with open(tmp, "wb") as fh:
        fh.write(content)
        fh.flush()
        os.fsync(fh.fileno())
    os.chmod(tmp, 0o644)
    os.replace(tmp, path)
    return {"path": op["path"], "md5": hashlib.md5(content).hexdigest(), "size": len(content)}


ALIAS = {"mohajer_frame_counter": "matchbox_frame_counter", "imu_acc_x_g": "imu_acc_x", "imu_acc_y_g": "imu_acc_y",
         "imu_acc_z_g": "imu_acc_z", "imu_gyr_x_dps": "imu_gyr_x", "imu_gyr_y_dps": "imu_gyr_y",
         "imu_gyr_z_dps": "imu_gyr_z"}


def make_dataset(op, stamp):
    run = P(op["run"]).rstrip("/")
    fl, fr = os.path.join(run, "frames_log.tsv"), os.path.join(run, "frames")
    if not (os.path.isfile(fl) and os.path.isdir(fr)):
        raise RuntimeError("%s has no frames_log.tsv or frames/" % op["run"])
    lines = open(fl, "rb").read().replace(b"\0", b"").decode("utf-8", "replace").splitlines()
    h = lines[0].split("\t")
    i_file, i_fc = h.index("file"), h.index("mohajer_frame_counter")
    i_t = h.index("wall_unix_sec") if "wall_unix_sec" in h else None
    out = os.path.join(run, "timestamps_hil.txt")
    tmp = out + ".station-tmp"
    n = missing = 0
    fc_lo = fc_hi = None
    with open(tmp, "w") as o:
        o.write("\t".join(["frame_index", "image_path", "camera_unix", "serial_unix"] + [ALIAS.get(c, c) for c in h]) + "\n")
        for ln in lines[1:]:
            q = ln.split("\t")
            if len(q) < len(h) or not os.path.exists(os.path.join(fr, q[i_file])):
                missing += 1
                continue
            t = q[i_t] if i_t is not None else "0"
            o.write("\t".join([str(n), q[i_file], t, t] + q[:len(h)]) + "\n")
            fc = int(float(q[i_fc]))
            fc_lo = fc if fc_lo is None else min(fc_lo, fc)
            fc_hi = fc if fc_hi is None else max(fc_hi, fc)
            n += 1
    if not n:
        os.unlink(tmp)
        raise RuntimeError("no frame of %s has its image" % op["run"])
    os.replace(tmp, out)
    return {"run": op["run"], "out": out[len(ROOT):] if ROOT else out, "frames": n, "without_image": missing,
            "fc_lo": fc_lo, "fc_hi": fc_hi}


def trash_file(op, stamp):
    src, dst = P(op["path"]), P(op["dst"])
    if not os.path.lexists(src):
        raise RuntimeError("%s no longer exists on the board" % op["path"])
    if os.path.isdir(src) and not os.path.islink(src):
        raise RuntimeError("%s is a folder, not a file" % op["path"])
    if os.path.lexists(dst):
        raise RuntimeError("%s already exists; not overwritten" % op["dst"])
    d = os.path.dirname(dst)
    if not os.path.isdir(d):
        os.makedirs(d)
    os.rename(src, dst)
    return {"path": op["path"], "moved_to": op["dst"]}


def archive_move(op, stamp):
    src, dst = P(op["path"]), P(op["dst"])
    if not os.path.lexists(src):
        raise RuntimeError("%s no longer exists on the board" % op["path"])
    if os.path.lexists(dst):
        raise RuntimeError("%s already exists; not overwritten" % op["dst"])
    d = os.path.dirname(dst)
    if not os.path.isdir(d):
        os.makedirs(d)
    os.rename(src, dst)
    return {"path": op["path"], "moved_to": op["dst"]}


def rmdir_empty(op, stamp):
    d = P(op["path"])
    if os.path.islink(d) or not os.path.isdir(d):
        return {"path": op["path"], "removed": False}
    try:
        os.rmdir(d)
    except OSError:
        return {"path": op["path"], "removed": False, "left": len(os.listdir(d))}
    return {"path": op["path"], "removed": True}


def newest_write(d, depth=2):
    """The newest modification time of <d> and of what lies in its top <depth> levels."""
    newest = os.lstat(d).st_mtime
    stack = [(d, 0)]
    while stack:
        cur, lv = stack.pop()
        try:
            it = os.scandir(cur)
        except OSError:
            continue
        with it:
            for e in it:
                try:
                    m = e.stat(follow_symlinks=False).st_mtime
                except OSError:
                    continue
                if m > newest:
                    newest = m
                if lv + 1 < depth and e.is_dir(follow_symlinks=False):
                    stack.append((e.path, lv + 1))
    return newest


def users_of(d):
    """Processes (that this user may look at) with a file open in <d>, or working in it."""
    pids = []
    prefix = os.path.realpath(d).rstrip("/") + "/"
    try:
        procs = [x for x in os.listdir("/proc") if x.isdigit()]
    except OSError:
        return pids
    for pid in procs:
        if int(pid) == os.getpid():
            continue
        links = []
        try:
            links.append(os.readlink("/proc/%s/cwd" % pid))
        except OSError:
            pass
        try:
            for fd in os.listdir("/proc/%s/fd" % pid):
                try:
                    links.append(os.readlink("/proc/%s/fd/%s" % (pid, fd)))
                except OSError:
                    pass
        except OSError:
            pass
        if any((l.rstrip("/") + "/").startswith(prefix) for l in links):
            pids.append(int(pid))
    return pids


def delete_dir(op, stamp):
    path, root = op["path"].rstrip("/"), op["root"].rstrip("/")
    rest = path[len(root) + 1:] if path.startswith(root + "/") else ""
    if len(root) < 2 or not rest or "/" in rest or rest in (".", ".."):
        raise RuntimeError("%s is not a folder directly in %s; not deleted" % (path, root))
    d = P(path)
    if os.path.islink(d) or not os.path.isdir(d):
        raise RuntimeError("%s is not a folder (or is a link); not deleted" % path)
    guard = float(op.get("guard_s", 30))
    age = time.time() - newest_write(d)
    if age < guard:
        raise RuntimeError("%s was written %d s ago and may still be recording; not deleted" % (path, int(max(age, 0))))
    pids = users_of(d)
    if pids:
        raise RuntimeError("%s is in use by process %s; not deleted" % (path, ", ".join(str(x) for x in pids[:5])))
    errors = []
    shutil.rmtree(d, onerror=lambda fn, p, exc: errors.append("%s: %s" % (p[len(ROOT):] if ROOT else p, exc[1])))
    if errors:
        raise RuntimeError("%s was only partly deleted (%d errors, first: %s)" % (path, len(errors), errors[0]))
    return {"path": path, "deleted": True}


def append_line(op, stamp):
    with open(P(op["path"]), "a") as fh:
        fh.write(op["line"].rstrip("\n") + "\n")
    return {"path": op["path"]}


OPS = {"write_file": write_file, "copy_file": copy_file, "switch_symlink": switch_symlink, "append_line": append_line,
       "create_file": create_file, "make_dataset": make_dataset, "trash_file": trash_file, "delete_dir": delete_dir,
       "archive_move": archive_move, "rmdir_empty": rmdir_empty}


def main():
    global ROOT
    ap = argparse.ArgumentParser()
    ap.add_argument("--request", required=True)
    ap.add_argument("--root", default="")
    a = ap.parse_args()
    ROOT = os.path.realpath(a.root) if a.root else ""
    try:
        req = json.loads(base64.b64decode(a.request))
    except Exception as e:
        print(json.dumps({"ok": False, "error": "bad request: %s" % e, "results": []}))
        return 2
    stamp = req.get("stamp") or time.strftime("%Y%m%d-%H%M%S")
    results = []
    for i, op in enumerate(req.get("ops", [])):
        fn = OPS.get(op.get("op"))
        if fn is None:
            print(json.dumps({"ok": False, "error": "unknown operation %r" % op.get("op"), "results": results, "failed": i}))
            return 2
        try:
            results.append(fn(op, stamp))
        except Exception as e:
            print(json.dumps({"ok": False, "error": "%s: %s" % (type(e).__name__, e), "results": results, "failed": i}))
            return 1
    print(json.dumps({"ok": True, "results": results}))
    return 0


if __name__ == "__main__":
    sys.exit(main())
