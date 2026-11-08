#!/usr/bin/env python3
"""A fake BASIR board for the field edition's tests (BASIR Station HIL): one build whose serial-HIL config replays a
Kashan recording, and the datasets, maps and DEMs a board in the field carries.

    python3 fixtures/make_field_board.py <root>      (the probe reads it with --root <root>)

On it:
  data/Kashan_2     timestamps.txt and 30 images; under map/kashan (named by the configs) and DEM/esfahan.tif
  data/Abyek_1      timestamps.txt and 30 images; under map/Sattlite/merged_all and DEM/tehran_abyek_dem.tif
  data/Varamin_3    timestamps.txt and 30 images; under map/Sattlite/merged_all, no DEM under it
  data/Hadi_1       timestamps.txt and 30 images; a DEM under it, no map tile
  data/Empty_1      timestamps.txt, no image
  Camera_logger/15_2023-11-21_20-57-20  a logger session over Abyek (timestamps.txt, images, serial_full.txt)
The service runs the build's serial-HIL config (serial_hil_dataset.cfg) on Kashan_2."""
import math
import os
import struct
import sys

M = "/home/vns/Desktop/moj"
B = M + "/Basir_HIL_7948b22"
FLIGHT = "serial_hil_imx_flight.cfg"
HIL = "serial_hil_dataset.cfg"

# where each recording flew: (first lat, first lon), a straight line 60 frames long
AREAS = {
    "Kashan_2": (33.980, 51.400),
    "Abyek_1": (36.040, 50.530),
    "Varamin_3": (35.320, 51.640),
    "Hadi_1": (34.600, 50.900),
    "Empty_1": (33.985, 51.405),
}
LOGGER = "/home/vns/Camera_logger/15_2023-11-21_20-57-20"
ROWS = 60
STEP = 0.0002  # degrees per frame, along both axes


def put(root, path, data, mode=None):
    p = root + path
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "wb") as f:
        f.write(data if isinstance(data, bytes) else data.encode("utf-8"))
    if mode:
        os.chmod(p, mode)


def track(lat0, lon0):
    return [(lat0 + i * STEP, lon0 + i * STEP) for i in range(ROWS)]


def table(lat0, lon0):
    rows = ["frame_index\tcamera_unix\tmatchbox_frame_counter\tfus_lat\tfus_lon\tfus_alt"]
    for i, (la, lo) in enumerate(track(lat0, lon0)):
        rows.append("%d\t%.1f\t%d\t%.6f\t%.6f\t1650" % (i, 1700600242.0 + i * 0.2, 162646 + 10 * i, la, lo))
    return "\n".join(rows) + "\n"


def tile_xy(lat, lon, zoom=18):
    n = 2.0 ** zoom
    return (int((lon + 180.0) / 360.0 * n), int((1.0 - math.asinh(math.tan(math.radians(lat))) / math.pi) / 2.0 * n))


def tiles(root, tile_root, lat0, lon0):
    for la, lo in track(lat0, lon0):
        x, y = tile_xy(la, lo)
        put(root, "%s/18/%d/%d.png" % (tile_root, x, y), b"\xff\xd8 tile")


def geotiff(lat_top, lon_left, size_deg, n=40, value=1500):
    """A plain GeoTIFF the probe reads (16-bit signed, one row per strip): n x n pixels over size_deg degrees."""
    d = size_deg / n
    tags = []  # (tag, type, count, payload bytes)
    sh = lambda v: struct.pack("<H", v) + b"\0\0"
    tags.append((256, 3, 1, sh(n)))
    tags.append((257, 3, 1, sh(n)))
    tags.append((258, 3, 1, sh(16)))
    tags.append((259, 3, 1, sh(1)))
    tags.append((273, 4, n, None))            # strip offsets: filled below
    tags.append((278, 3, 1, sh(1)))
    tags.append((339, 3, 1, sh(2)))
    tags.append((33550, 12, 3, struct.pack("<3d", d, d, 0.0)))
    tags.append((33922, 12, 6, struct.pack("<6d", 0.0, 0.0, 0.0, lon_left, lat_top, 0.0)))
    ifd = 8
    extra = ifd + 2 + 12 * len(tags) + 4
    payloads, offs = [], {}
    cur = extra
    for tag, typ, cnt, data in tags:
        size = {3: 2, 4: 4, 12: 8}[typ] * cnt
        if size > 4:
            offs[tag] = cur
            cur += size
    pixels = cur
    row = struct.pack("<%dh" % n, *([value] * n))
    strips = struct.pack("<%dI" % n, *[pixels + i * len(row) for i in range(n)])
    out = b"II" + struct.pack("<HI", 42, ifd) + struct.pack("<H", len(tags))
    for tag, typ, cnt, data in tags:
        if tag == 273:
            data = strips
        if tag in offs:
            out += struct.pack("<HHII", tag, typ, cnt, offs[tag])
            payloads.append(data)
        else:
            out += struct.pack("<HHI", tag, typ, cnt) + data[:4]
    out += struct.pack("<I", 0)
    for p in payloads:
        out += p
    assert len(out) == pixels, (len(out), pixels)
    return out + row * n


def build(root):
    root = root.rstrip("/")
    put(root, B + "/build/basir", b"\0basir\0", 0o755)
    put(root, B + "/run_basir_hil.sh",
        '#!/bin/bash\nBASE_DIR="%s/Basir_HIL"\nCONFIG="$BASE_DIR/config/%s"\nexec "$BASE_DIR/build/basir" "$CONFIG" --no-viz >> /dev/null 2>&1\n' % (M, HIL))
    flight = ("# Camera calibration TAKI_2026-10-18_HADI1 (calibrated 2026-10-18): this board's own camera.\n"
              "[data]\nfile = %s/data/Kashan_2/timestamps.txt\nimages_dir = %s/data/Kashan_2\nformat = new\nmin_frame_index = 0\n"
              "heading_offset_deg = 180.0\n\n[map]\ntiles_root = %s/data/map/kashan\ndem_path = %s/data/map/DEM/esfahan.tif\n"
              "lens_cx = 745.47\n\n[streamer]\nport = /dev/ttyTHS1\nbaud = 921600\n\n[hil_camera_serial]\nenabled = true\n") % (M, M, M, M)
    put(root, B + "/config/" + FLIGHT, flight)
    hil = ("# BASIR Station: serial HIL config, made from %s (recorded frames instead of the live camera).\n"
           "# It differs from that config only in data.file, data.images_dir, data.format, data.min_frame_index, hil_camera_serial.enabled,\n"
           "# map.tiles_root and map.dem_path; BASIR Station writes every other key into both.\n" % FLIGHT) + flight.replace(
        "[hil_camera_serial]\nenabled = true", "[hil_camera_serial]\nenabled = false")
    put(root, B + "/config/" + HIL, hil)
    link = root + M + "/Basir_HIL"
    if not os.path.lexists(link):
        os.symlink("Basir_HIL_7948b22", link)
    for name, (la, lo) in AREAS.items():
        put(root, "%s/data/%s/timestamps.txt" % (M, name), table(la, lo))
        if name != "Empty_1":
            for i in range(30):
                put(root, "%s/data/%s/frame_%06d.jpg" % (M, name, i), b"\xff\xd8 jpeg")
    tiles(root, M + "/data/map/kashan", *AREAS["Kashan_2"])
    for name in ("Abyek_1", "Varamin_3"):
        tiles(root, M + "/data/map/Sattlite/merged_all", *AREAS[name])
    put(root, M + "/data/map/DEM/esfahan.tif", geotiff(34.2, 51.2, 0.5))
    put(root, M + "/data/map/DEM/tehran_abyek_dem.tif", geotiff(36.3, 50.3, 0.5))
    put(root, M + "/data/map/DEM/hadi.tif", geotiff(34.8, 50.7, 0.5))
    put(root, LOGGER + "/timestamps.txt", table(36.045, 50.535))
    put(root, LOGGER + "/serial_full.txt", "t\tframe\n" + "1\t2\n" * 40)
    for i in range(20):
        put(root, LOGGER + "/frame_%06d.jpg" % i, b"\xff\xd8 jpeg")
    tiles(root, M + "/data/map/Sattlite/merged_all", 36.045, 50.535)
    put(root, "/_cmd/systemctl_show.txt",
        "Id=basir-hil.service\nLoadState=loaded\nActiveState=active\nSubState=running\nUnitFileState=enabled\nMainPID=0\n"
        "WorkingDirectory=%s/Basir_HIL\nExecStart={ path=%s/Basir_HIL/run_basir_hil.sh ; argv[]=%s/Basir_HIL/run_basir_hil.sh ; }\n"
        "FragmentPath=/etc/systemd/system/basir-hil.service\n\nId=basir-bridge.service\nLoadState=not-found\n" % (M, M, M))
    put(root, "/_cmd/id.txt", "user=vns home=/home/vns groups=vns\n")
    return root


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("usage: make_field_board.py <root>")
    build(sys.argv[1])
