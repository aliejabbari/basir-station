#!/usr/bin/env python3
"""Cuts the ground-control fixtures out of recorded BASIR runs: a time window of a run folder (main TSV,
classical TSV, MOHAJER and Poori TX logs, config_used.cfg), gzipped, kept as BASIR wrote them.

  make_fixtures.py <run folder> <out folder> <start s> <length s>

The window is in the main TSV's own time (camera_unix_sec), from its first row. Classical rows go with
their frame index, MOHAJER TX rows with their frame counter, Poori TX rows with the window's wall time
(their fix's frame index, else the tick's time between the window's first and last fix)."""
import gzip, os, shutil, sys

src, out, start, length = sys.argv[1], sys.argv[2], float(sys.argv[3]), float(sys.argv[4])
os.makedirs(out, exist_ok=True)
names = os.listdir(src)
side = ("_classical.tsv", "tx_sent.tsv", "poori_tx.tsv", "_ground_speed.tsv", ".inputs.tsv", ".attempts.tsv", "frames_log.tsv")
main = sorted([n for n in names if n.endswith(".tsv") and not n.endswith(side)], key=len)[0]


def rows(name):
    with open(os.path.join(src, name), encoding="utf-8", errors="replace") as f:
        lines = f.read().split("\n")
    head = lines[0].split("\t")
    return lines[0], [l for l in lines[1:] if l.strip()], head


def write(name, header, lines):
    with gzip.open(os.path.join(out, name + ".gz"), "wt", encoding="utf-8", compresslevel=9) as f:
        f.write(header + "\n")
        for l in lines:
            f.write(l + "\n")


h, main_rows, mh = rows(main)
it, ifr, ifc = mh.index("camera_unix_sec"), mh.index("frame_index"), mh.index("mohajer_frame_counter")
t0 = float(main_rows[0].split("\t")[it])
keep = [l for l in main_rows if start <= float(l.split("\t")[it]) - t0 < start + length]
frames = {int(l.split("\t")[ifr]) for l in keep}
fcs = [int(l.split("\t")[ifc]) for l in keep]
write(main, h, keep)
print(main, len(keep), "rows")
cls = [n for n in names if n.endswith("_classical.tsv")]
if cls:
    h, r, ch = rows(cls[0])
    k = [l for l in r if int(l.split("\t")[ch.index("frame_index")]) in frames]
    write(cls[0], h, k)
    print(cls[0], len(k), "rows")
if "basir_tx_sent.tsv" in names:
    h, r, th = rows("basir_tx_sent.tsv")
    i = th.index("mohajer_frame_counter")
    k = [l for l in r if fcs and min(fcs) <= int(l.split("\t")[i]) <= max(fcs)]
    write("basir_tx_sent.tsv", h, k)
    print("basir_tx_sent.tsv", len(k), "rows")
if "basir_poori_tx.tsv" in names:
    h, r, ph = rows("basir_poori_tx.tsv")
    iw, ii = ph.index("wall_unix_sec"), ph.index("frame_index")
    walls = [float(l.split("\t")[iw]) for l in r if l.split("\t")[ii] and int(l.split("\t")[ii]) in frames]
    k = [l for l in r if walls and min(walls) - 0.5 <= float(l.split("\t")[iw]) <= max(walls) + 0.5]
    write("basir_poori_tx.tsv", h, k)
    print("basir_poori_tx.tsv", len(k), "rows")
shutil.copy(os.path.join(src, "config_used.cfg"), os.path.join(out, "config_used.cfg"))
