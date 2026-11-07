#!/usr/bin/env python3
"""BASIR Station: what a board's boot set-up holds, before the camera driver is installed.

Read-only. Prints one JSON object: the running kernel, /boot/extlinux/extlinux.conf (text and
md5), the device trees in /boot/dtb, the DT the board booted with, every nv_imx296.ko under the
kernel's module tree, /etc/modules-load.d/imx296.conf and the overlays in /boot (with md5).
Python 3.6 and newer, standard library only.
"""

import hashlib
import json
import os
import sys


def md5_of(path):
    h = hashlib.md5()
    try:
        with open(path, "rb") as fh:
            for block in iter(lambda: fh.read(1 << 20), b""):
                h.update(block)
    except (IOError, OSError):
        return None
    return h.hexdigest()


def read_text(path, limit=1 << 20):
    try:
        with open(path, "rb") as fh:
            return fh.read(limit).decode("utf-8", "replace")
    except (IOError, OSError):
        return None


def main():
    kernel = os.uname()[2]
    out = {"kernel": kernel}
    ext = "/boot/extlinux/extlinux.conf"
    out["extlinux"] = {"path": ext, "exists": os.path.isfile(ext), "text": read_text(ext), "md5": md5_of(ext)}
    try:
        out["dtbs"] = sorted(n for n in os.listdir("/boot/dtb") if n.endswith(".dtb"))
    except OSError:
        out["dtbs"] = []
    dts = read_text("/proc/device-tree/nvidia,dtsfilename", 4096)
    out["dts_filename"] = dts.strip("\x00\n ") if dts else None
    copies = []
    base = os.path.join("/lib/modules", kernel)
    for root, _dirs, files in os.walk(base):
        for name in files:
            if name == "nv_imx296.ko":
                p = os.path.join(root, name)
                copies.append({"path": p, "md5": md5_of(p)})
    out["module_copies"] = sorted(copies, key=lambda c: c["path"])
    out["module_dir_exists"] = os.path.isdir(base)
    conf = "/etc/modules-load.d/imx296.conf"
    out["modules_load"] = {"path": conf, "text": read_text(conf), "md5": md5_of(conf)}
    overlays = []
    try:
        for n in sorted(os.listdir("/boot")):
            if n.endswith(".dtbo"):
                overlays.append({"path": "/boot/" + n, "md5": md5_of("/boot/" + n)})
    except OSError:
        pass
    out["boot_overlays"] = overlays
    out["loaded"] = os.path.isdir("/sys/module/nv_imx296")
    sys.stdout.write(json.dumps(out))


if __name__ == "__main__":
    main()
