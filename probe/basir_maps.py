# -*- coding: utf-8 -*-
"""
An inventory of a tile tree, small enough to send over a socket.

The station has to answer one question about every unit: does this aircraft
carry the map it is going to fly over. Answering it means comparing two trees
of several hundred thousand files that live on different machines, so the
comparison cannot be done by listing files — it has to be done on a summary,
and the summary has to be exact or it is worse than useless.

The summary is a run-length encoding. Tiles are downloaded in rectangles, so a
column of a tile tree is almost always one unbroken run of y values:

    18/167655/{105601 … 105712}.png   ->   "167655": [[105601, 105712]]

651,048 files become about 60 kB of JSON, which compresses to a few kB, and —
this is the point — set operations on the runs are exact. The coverage
percentage is a real intersection of two tile sets, not an estimate from
counts, and the list of tiles to send is derived from the same arithmetic that
produced the percentage. What you are shown and what gets transferred can
never disagree.

BASIR Station 2 pipes this file to the board over SSH (`python3 - --inventory ROOT DEM...`) and
scans its own folders with a Rust port of `scan` that must give the same index.

This file runs unchanged on the station and on the unit. That is deliberate:
if the two sides scanned with different code, every difference would first
have to be proved to be real rather than a difference of method.

Standard library only — the unit has no third-party packages and must never
need internet to be inspected.
"""

import base64
import json
import math
import os
import struct
import zlib

# Bumped whenever the index changes shape. The station refuses to compare an
# index it does not understand rather than compute a wrong percentage from it:
# a unit deployed months ago is a normal thing to meet, and the failure it
# would otherwise produce — a plausible but wrong coverage figure — is the one
# failure this page must never produce.
FORMAT = 1

TILE_EXT = (".png", ".jpg", ".jpeg", ".webp")
ODD_CAP = 20000           # keep oddly-named tiles verbatim, up to a sane limit


# ─────────────────────────── slippy-map geometry ───────────────────────────
def tile2lon(x, z):
    return x / (1 << z) * 360.0 - 180.0


def tile2lat(y, z):
    n = math.pi - 2.0 * math.pi * y / (1 << z)
    return math.degrees(math.atan(math.sinh(n)))


def lon2tile(lon, z):
    return (lon + 180.0) / 360.0 * (1 << z)


def lat2tile(lat, z):
    lat = max(-85.05112878, min(85.05112878, lat))
    r = math.radians(lat)
    return (1.0 - math.log(math.tan(r) + 1.0 / math.cos(r)) / math.pi) / 2.0 * (1 << z)


def gsd(z, lat):
    """Ground sample distance in metres per pixel — what a zoom level buys."""
    return 156543.03392 * math.cos(math.radians(lat)) / (1 << z)


# ─────────────────────────── run-length set algebra ─────────────────────────
# Ranges are inclusive [lo, hi] pairs, sorted and non-overlapping. Every
# operation returns that same normal form, so they compose without surprises.
def rl_norm(rs):
    if not rs:
        return []
    rs = sorted((int(a), int(b)) for a, b in rs)
    out = [list(rs[0])]
    for a, b in rs[1:]:
        if a <= out[-1][1] + 1:
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return [[a, b] for a, b in out]


def rl_from(vals):
    """A sorted list of ints -> runs. The hot path of a scan."""
    if not vals:
        return []
    vals = sorted(vals)
    out = [[vals[0], vals[0]]]
    for v in vals[1:]:
        if v == out[-1][1] + 1:
            out[-1][1] = v
        elif v != out[-1][1]:
            out.append([v, v])
    return out


def rl_len(rs):
    return sum(b - a + 1 for a, b in rs)


def rl_and(a, b):
    out, i, j = [], 0, 0
    while i < len(a) and j < len(b):
        lo = max(a[i][0], b[j][0])
        hi = min(a[i][1], b[j][1])
        if lo <= hi:
            out.append([lo, hi])
        if a[i][1] < b[j][1]:
            i += 1
        else:
            j += 1
    return out


def rl_sub(a, b):
    """a minus b — the tiles one side has and the other does not."""
    out = []
    j = 0
    for lo, hi in a:
        cur = lo
        while j < len(b) and b[j][1] < cur:
            j += 1
        k = j
        while k < len(b) and b[k][0] <= hi:
            if b[k][0] > cur:
                out.append([cur, min(hi, b[k][0] - 1)])
            cur = max(cur, b[k][1] + 1)
            if cur > hi:
                break
            k += 1
        if cur <= hi:
            out.append([cur, hi])
    return out


def rl_clip(rs, lo, hi):
    out = []
    for a, b in rs:
        a2, b2 = max(a, lo), min(b, hi)
        if a2 <= b2:
            out.append([a2, b2])
    return out


def rl_iter(rs):
    for a, b in rs:
        for v in range(a, b + 1):
            yield v


# ─────────────────────────────── scanning ───────────────────────────────────
def _num(name):
    return name.isdigit() or (name[:1] == "-" and name[1:].isdigit())


def _scan_col(xp):
    """One column folder: its y runs, bytes, extension counts and the oddly named tiles in it."""
    ys, nbytes, exts, odd = [], 0, {}, []
    try:
        for e in os.scandir(xp):
            fn = e.name
            stem, dot, ext = fn.rpartition(".")
            if not dot:
                continue
            ext = "." + ext.lower()
            if ext not in TILE_EXT:
                continue
            try:
                sz = e.stat().st_size
            except OSError:
                sz = 0
            if not _num(stem):
                # A tile whose name is not a number is not addressable by the loader, but it is
                # still a file that has to be carried across; keep it by name so it is not dropped.
                odd.append(fn)
                continue
            exts[ext] = exts.get(ext, 0) + 1
            nbytes += sz
            ys.append(int(stem))
    except OSError:
        pass
    return [rl_from(ys), nbytes, exts, odd]


def scan(root, progress=None, cache=None, new_cache=None):
    """
    Walk a tile tree and return its inventory.

    Every tile is stat'ed rather than sampled. A sample was tried first and was
    wrong by 13% on the real tree — edge columns hold smaller tiles, so any
    per-column sample under-reports — and the number is used to decide whether
    11 GB will fit on the unit's disk, which is not a place for an estimate.
    Statting all 651,048 files costs 0.9 s against 0.1 s for names alone.

    progress(done_dirs, total_dirs, zoom) is called as it goes, because on a
    cold cache this takes several seconds over 1,350 directories and a UI that
    freezes silently looks broken.

    `cache` ({z: {x: [mtime_ns, runs, bytes, exts, odd]}}) lets a column whose folder mtime has not
    changed be taken as it was: adding, removing or renaming a tile changes its folder's mtime, so
    after a copy only the columns that received tiles are listed again. `new_cache` (a dict) is
    filled with the columns as they are now.
    """
    idx = {"root": root, "ok": False, "error": "", "zooms": {}, "n": 0,
           "meta": None, "meta_error": "", "bytes": 0, "format": FORMAT}
    if not root or not os.path.isdir(root):
        idx["error"] = "not a directory: %s" % (root or "—")
        return idx

    try:
        zdirs = sorted((e.name for e in os.scandir(root)
                        if e.is_dir() and _num(e.name)), key=int)
    except OSError as e:
        idx["error"] = str(e)
        return idx

    cols_by_z = []
    total = 0
    for z in zdirs:
        try:
            xs = sorted(((e.name, e) for e in os.scandir(os.path.join(root, z))
                         if e.is_dir() and _num(e.name)), key=lambda t: int(t[0]))
        except OSError:
            xs = []
        total += len(xs)
        cols_by_z.append((z, xs))
    done = 0
    rescanned = 0

    for z, xs in cols_by_z:
        zp = os.path.join(root, z)
        cols, colb, exts, odd = {}, {}, {}, []
        n = zbytes = 0
        x0 = y0 = None
        x1 = y1 = None
        over = False
        zc = (cache or {}).get(z, {})
        nz = {}
        for xn, ent in xs:
            col = None
            try:
                mt = ent.stat().st_mtime_ns if cache is not None or new_cache is not None else None
            except OSError:
                mt = None
            c = zc.get(xn)
            if mt is not None and c and c[0] == mt:
                col = c[1:]
            else:
                col = _scan_col(os.path.join(zp, xn))
                rescanned += 1
            if mt is not None:
                nz[xn] = [mt] + col
            runs, nbytes, cexts, codd = col
            for o in codd:
                if len(odd) < ODD_CAP:
                    odd.append("%s/%s" % (xn, o))
                else:
                    over = True
            done += 1
            if progress and (done & 127) == 0:
                progress(done, total, int(z))
            if not runs:
                continue
            for k, v in cexts.items():
                exts[k] = exts.get(k, 0) + v
            cols[xn] = runs
            colb[xn] = nbytes
            n += rl_len(runs)
            zbytes += nbytes
            xv = int(xn)
            x0 = xv if x0 is None else min(x0, xv)
            x1 = xv if x1 is None else max(x1, xv)
            y0 = runs[0][0] if y0 is None else min(y0, runs[0][0])
            y1 = runs[-1][1] if y1 is None else max(y1, runs[-1][1])
        if new_cache is not None:
            new_cache[z] = nz

        if not cols:
            continue
        ext = max(exts, key=exts.get) if exts else ".png"
        if len(exts) > 1:
            # Two extensions in one tree is always a merge artefact. Record the
            # minority files by name so a transfer never silently drops them.
            more, o2 = _collect_odd(zp, cols, ext, len(odd))
            odd += more
            over = over or o2
        idx["zooms"][z] = {
            "cols": cols, "colb": colb, "n": n, "ext": ext, "exts": exts,
            "x0": x0, "x1": x1, "y0": y0, "y1": y1,
            "mean_bytes": round(zbytes / n, 1), "bytes": zbytes,
            "odd": odd, "odd_overflow": over,
            "west": tile2lon(x0, int(z)), "east": tile2lon(x1 + 1, int(z)),
            "north": tile2lat(y0, int(z)), "south": tile2lat(y1 + 1, int(z)),
        }
        idx["n"] += n
        idx["bytes"] += zbytes

    read_meta(root, idx)
    idx["ok"] = True
    idx["free"] = disk(root)
    idx["rescanned"] = rescanned
    return idx


def read_meta(root, idx):
    """metadata.json as JSON and as text: BASIR does not parse JSON, it searches the text for
    `"minzoom"` and reads the number after the colon, so the station checks the text too."""
    mp = os.path.join(root, "metadata.json")
    idx["meta"], idx["meta_error"], idx["meta_raw"] = None, "", None
    try:
        with open(mp, "rb") as fh:
            raw = fh.read(1 << 20)
        text = raw.decode("utf-8")
        idx["meta_raw"] = text[:65536]
        idx["meta"] = json.loads(text)
    except FileNotFoundError:
        idx["meta_error"] = "metadata.json is missing"
    except Exception as e:
        idx["meta_error"] = "metadata.json is unreadable: %s" % str(e)[:80]


def _collect_odd(zp, cols, main_ext, already=0):
    out = []
    for xn in cols:
        try:
            for fn in os.listdir(os.path.join(zp, xn)):
                low = fn.lower()
                if not low.endswith(main_ext) and \
                        any(low.endswith(e) for e in TILE_EXT):
                    out.append("%s/%s" % (xn, fn))
                    if len(out) + already >= ODD_CAP:
                        return out, True
        except OSError:
            pass
    return out, False


def disk(path):
    try:
        st = os.statvfs(path)
        return {"total": st.f_blocks * st.f_frsize, "free": st.f_bavail * st.f_frsize}
    except OSError:
        return {"total": 0, "free": 0}


# ───────────────────────────────── the wire ─────────────────────────────────
def to_wire(idx):
    """Compress: a z18 index is ~60 kB of JSON and ~6 kB after deflate."""
    return base64.b64encode(
        zlib.compress(json.dumps(idx, separators=(",", ":")).encode(), 6)).decode()


def from_wire(blob):
    return json.loads(zlib.decompress(base64.b64decode(blob)).decode())


# ─────────────────────────────── comparison ─────────────────────────────────
def compare(host, unit, box=None):
    """
    Per zoom: how much of the host's coverage the unit actually carries.

    `box` is (west, south, east, north) in degrees; when given, both sides are
    clipped to it first, so the answer is 'how much of THIS area is on the
    unit' rather than of the whole world.
    """
    out = {"zooms": {}, "host": 0, "unit": 0, "both": 0, "missing": 0, "extra": 0}
    zs = sorted(set(host.get("zooms", {})) | set(unit.get("zooms", {})), key=int)
    for z in zs:
        h = _cols(host, z, box)
        u = _cols(unit, z, box)
        hz = host.get("zooms", {}).get(z, {})
        colb, allcols = hz.get("colb", {}), hz.get("cols", {})
        hn = un = bn = gapb = 0
        for x, runs in h.items():
            nh = rl_len(runs)
            hn += nh
            nb = rl_len(rl_and(runs, u[x])) if x in u else 0
            bn += nb
            # Bytes are apportioned from this column's own total, not from a
            # tree-wide mean: tile size varies by an order of magnitude between
            # a city block and open desert, and the number is used to decide
            # whether the transfer fits in the time and the disk available.
            whole = rl_len(allcols.get(x, runs)) or 1
            gapb += (nh - nb) * (colb.get(x, 0) / whole)
        for x, runs in u.items():
            un += rl_len(runs)
        row = {"host": hn, "unit": un, "both": bn,
               "missing": hn - bn, "extra": un - bn,
               "bytes_missing": int(gapb),
               "pct": (100.0 * bn / hn) if hn else (100.0 if un else 0.0)}
        out["zooms"][z] = row
        for k in ("host", "unit", "both", "missing", "extra"):
            out[k] += row[k]
    out["pct"] = (100.0 * out["both"] / out["host"]) if out["host"] else 0.0
    out["bytes_missing"] = sum(r["bytes_missing"] for r in out["zooms"].values())
    return out


def _cols(idx, z, box=None):
    """The columns of one zoom, optionally clipped to a lon/lat box."""
    zi = idx.get("zooms", {}).get(z)
    if not zi:
        return {}
    cols = zi["cols"]
    if not box:
        return cols
    zn = int(z)
    xa, xb, ya, yb = box_to_tiles(box, zn)
    out = {}
    for x, runs in cols.items():
        xv = int(x)
        if xv < xa or xv > xb:
            continue
        r = rl_clip(runs, ya, yb)
        if r:
            out[x] = r
    return out


def box_to_tiles(box, z):
    """(west, south, east, north) degrees -> inclusive tile bounds at z."""
    w, s, e, n = box
    xa = int(math.floor(lon2tile(min(w, e), z)))
    xb = int(math.ceil(lon2tile(max(w, e), z))) - 1
    ya = int(math.floor(lat2tile(max(s, n), z)))
    yb = int(math.ceil(lat2tile(min(s, n), z))) - 1
    return xa, max(xa, xb), ya, max(ya, yb)


def missing_paths(host, unit, zooms=None, box=None):
    """
    Exactly the tiles the unit is short of, as paths relative to the tile root.

    This is the same set arithmetic the percentage came from, so the transfer
    can never be a different set of files than the one the operator was shown.
    """
    out = []
    zs = zooms or sorted(host.get("zooms", {}), key=int)
    for z in zs:
        z = str(z)
        zi = host.get("zooms", {}).get(z)
        if not zi:
            continue
        h = _cols(host, z, box)
        u = _cols(unit, z, box)
        ext = zi.get("ext", ".png")
        for x in sorted(h, key=int):
            gap = rl_sub(h[x], u.get(x, []))
            for y in rl_iter(gap):
                out.append("%s/%s/%d%s" % (z, x, y, ext))
        for rel in zi.get("odd", []):
            out.append("%s/%s" % (z, rel))
    return out


def derive(a, b, op):
    """
    A synthetic index holding a ∩ b, or a minus b, ready to be drawn.

    Drawing 'both' as the smaller of the two counts would be wrong in the way
    that matters: a cell where the unit holds every z18 tile but no z16 tile
    would come out 94% full and read as covered. The overlap has to be the
    actual overlap, so it is computed with the same run algebra as the
    percentage and drawn from that.
    """
    out = {"root": "", "zooms": {}, "n": 0}
    for z, zi in a.get("zooms", {}).items():
        bz = b.get("zooms", {}).get(z, {}).get("cols", {})
        cols, n = {}, 0
        for x, runs in zi["cols"].items():
            r = rl_and(runs, bz[x]) if x in bz else ([] if op == "and" else runs)
            if op == "sub" and x in bz:
                r = rl_sub(runs, bz[x])
            if r:
                cols[x] = r
                n += rl_len(r)
        if cols:
            out["zooms"][z] = dict(zi, cols=cols, n=n)
            out["n"] += n
    return out


# ──────────────────────────────── heat map ──────────────────────────────────
def grid(idx, zooms, zg, x0, y0, w, h):
    """
    Occupancy of a zg-zoom cell grid: cell -> how many of its tiles exist.

    Drawing 651,048 rectangles is not possible, and drawing the bounding box
    instead would hide exactly what matters — the holes. So the tree is
    rasterised into a coarse grid, where a partly-filled cell is a real signal:
    an area that looks covered but is not.
    """
    g = {}
    for z in zooms:
        zi = idx.get("zooms", {}).get(str(z))
        if not zi:
            continue
        sh = int(z) - zg
        if sh < 0:                       # coarser than the grid: one tile, many cells
            f = 1 << (-sh)
            for x, runs in zi["cols"].items():
                # Clip to the grid BEFORE iterating: a z12 tile on a z19 grid
                # covers 16,384 cells, almost all of them off-screen, and
                # walking them all is how a redraw turns into a freeze.
                ca = max(0, int(x) * f - x0)
                cb = min(w - 1, int(x) * f + f - 1 - x0)
                if ca > cb:
                    continue
                for a, b in runs:
                    ra = max(0, a * f - y0)
                    rb = min(h - 1, (b + 1) * f - 1 - y0)
                    for cx in range(ca, cb + 1):
                        for cy in range(ra, rb + 1):
                            g[(cx, cy)] = g.get((cx, cy), 0) + 1
            continue
        for x, runs in zi["cols"].items():
            cx = (int(x) >> sh) - x0
            if cx < 0 or cx >= w:
                continue
            for a, b in runs:
                ca, cb = (a >> sh) - y0, (b >> sh) - y0
                for cy in range(max(0, ca), min(h - 1, cb) + 1):
                    # tiles of this run inside this cell — the fill fraction
                    lo = max(a, (cy + y0) << sh)
                    hi = min(b, ((cy + y0 + 1) << sh) - 1)
                    g[(cx, cy)] = g.get((cx, cy), 0) + (hi - lo + 1)
    return g


def sample_grid(idx, zooms, zg, x0, y0, w, h):
    """
    One real tile per grid cell — the imagery to draw the coverage on top of.

    The map being inventoried IS satellite imagery, so the background does not
    have to be fetched from anywhere: a single tile from inside each cell,
    scaled down, mosaics into a true-colour picture of exactly the ground the
    unit carries. That matters at a deployment station, which has no internet
    and must not need any.

    Returns cell -> (zoom, x, y, ext, sub) where `sub` is None when the whole
    tile belongs to the cell, or an (fx0, fy0, fx1, fy1) fraction of the tile
    when one tile spans several cells.

    Coarsest zoom first: the imagery is identical at every level, so the level
    with the fewest files gives the same picture for a fraction of the reads.
    """
    out = {}
    for z in sorted((int(v) for v in zooms)):
        zi = idx.get("zooms", {}).get(str(z))
        if not zi:
            continue
        ext = zi.get("ext", ".png")
        sh = z - zg
        if sh >= 0:
            f = 1 << sh                       # f x f tiles inside one cell
            half = f / 2.0
            for xs, runs in zi["cols"].items():
                xv = int(xs)
                cx = (xv >> sh) - x0
                if cx < 0 or cx >= w:
                    continue
                dx = abs((xv % f) + 0.5 - half)
                for a, b in runs:
                    for cy in range(max(0, (a >> sh) - y0),
                                    min(h - 1, (b >> sh) - y0) + 1):
                        yv = max(a, min(b, ((cy + y0) << sh) + f // 2))
                        key = (cx, cy)
                        if key in out:
                            continue
                        # nearest the centre of the cell, so the mosaic does
                        # not sample only the edges of each cell
                        out[key] = (z, xv, yv, ext, None, dx)
        else:
            f = 1 << (-sh)                    # one tile covers f x f cells
            for xs, runs in zi["cols"].items():
                xv = int(xs)
                for a, b in runs:
                    for yv in range(a, b + 1):
                        for i in range(f):
                            cx = xv * f + i - x0
                            if cx < 0 or cx >= w:
                                continue
                            for j in range(f):
                                cy = yv * f + j - y0
                                if cy < 0 or cy >= h or (cx, cy) in out:
                                    continue
                                out[(cx, cy)] = (z, xv, yv, ext,
                                                 (i / f, j / f,
                                                  (i + 1) / f, (j + 1) / f), 0)
    return {k: v[:5] for k, v in out.items()}


def tile_path(root, z, x, y, ext):
    return os.path.join(root, str(z), str(x), "%d%s" % (y, ext))


def cell_capacity(zooms, zg):
    """How many tiles a full cell holds, so partial fill can be shown as a %."""
    tot = 0
    for z in zooms:
        sh = int(z) - zg
        tot += (1 << (2 * sh)) if sh > 0 else 1
    return max(1, tot)


def extent(idx, zooms=None):
    """(west, south, east, north) over the given zooms — None if empty."""
    zs = [str(z) for z in (zooms or idx.get("zooms", {}))]
    ws, ss, es, ns = [], [], [], []
    for z in zs:
        zi = idx.get("zooms", {}).get(z)
        if not zi:
            continue
        ws.append(zi["west"]); es.append(zi["east"])
        ss.append(zi["south"]); ns.append(zi["north"])
    if not ws:
        return None
    return (min(ws), min(ss), max(es), max(ns))


# ─────────────────────────────── metadata ───────────────────────────────────
def derive_meta(idx, base=None, only=None):
    """
    The metadata.json this tree should have.

    minzoom/maxzoom are the fields the loader actually reads, and a stale
    minzoom is silent: the loader simply ignores the levels below it and the
    map looks like it was never copied. So they are derived from what is on
    disk, never carried over. bounds/center follow the true tile extent.

    `only` (a list of levels chosen in BASIR Station) names exactly those
    levels: minzoom/maxzoom become their lowest and highest, so BASIR ignores
    the other levels on disk, and bounds follow their tiles.
    """
    meta = dict(base or {})
    zs = sorted((int(z) for z in idx.get("zooms", {})))
    if not zs:
        return meta
    lo, hi = (min(only), max(only)) if only else (zs[0], zs[-1])
    inside = [z for z in zs if lo <= z <= hi]
    ext = extent(idx, [z for z in range(lo, hi + 1)]) if only else extent(idx)
    if ext is None:
        ext = extent(idx)
    meta.setdefault("name", "merged-map")
    meta.setdefault("format", idx["zooms"][str((inside or zs)[0])].get("ext", ".png").lstrip("."))
    meta.setdefault("profile", "mercator")
    # an integer: BASIR reads the number after `"tilesize":`, and a quoted "256" reads as none
    meta["tilesize"] = 256
    meta.setdefault("scheme", "xyz")
    meta.setdefault("type", "overlay")
    meta["minzoom"] = lo
    meta["maxzoom"] = hi
    if ext:
        w, s, e, n = ext
        meta["bounds"] = "%.14f,%.14f,%.14f,%.14f" % (w, s, e, n)
        meta["center"] = "%.14f,%.14f" % ((w + e) / 2.0, (s + n) / 2.0)
    if only:
        meta["derived_note"] = ("minzoom/maxzoom set to the levels chosen in BASIR Station; "
                                "bounds derived from their tiles on this unit")
    else:
        meta["derived_note"] = ("minzoom/maxzoom/bounds derived from the tiles present "
                                "on this unit by basir-agent map inventory")
    return meta


def meta_faults(idx):
    """
    Where metadata.json disagrees with the tiles beside it.

    Faults come back as codes, not sentences. This module runs on the unit and
    is shared with the station, which is bilingual; a fault raised here and
    printed there has to be translatable, and a module that formats English
    prose cannot be.
    """
    out = []
    m = idx.get("meta")
    if m is None:
        return [{"code": "nometa", "text": idx.get("meta_error") or ""}]
    zs = sorted((int(z) for z in idx.get("zooms", {})))
    if not zs:
        return [{"code": "notiles"}]
    try:
        mn, mx = int(m.get("minzoom")), int(m.get("maxzoom"))
    except (TypeError, ValueError):
        return [{"code": "badzoom"}]
    have = set(zs)
    ghost = sorted(set(range(mn, mx + 1)) - have)
    hidden = sorted(z for z in have if z < mn or z > mx)
    if ghost:
        out.append({"code": "ghost", "z": ",".join("%d" % z for z in ghost)})
    if hidden:
        out.append({"code": "hidden", "z": ",".join("%d" % z for z in hidden)})
    return out


# ───────────────────────────── DEM inventory ────────────────────────────────
_T_WIDTH, _T_HEIGHT = 256, 257
_T_BITS, _T_FORMAT = 258, 339
_T_PIXSCALE, _T_TIEPOINT, _T_TRANSFORM, _T_GEOKEYS = 33550, 33922, 34264, 34735
_TSIZE = {1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 6: 1, 7: 1, 8: 2, 9: 4, 10: 8, 11: 4, 12: 8}


def read_geotiff(path):
    """
    A GeoTIFF's shape and geographic extent, without GDAL.

    The unit has no python GDAL binding and must not need one to say where its
    elevation data covers: that is three tags — image size, pixel scale and one
    tie point — and reading them here keeps DEM inventory a standard-library
    problem instead of a deployment problem.
    """
    d = {"path": path, "name": os.path.basename(path), "ok": False, "error": ""}
    try:
        d["bytes"] = os.path.getsize(path)
        with open(path, "rb") as fh:
            head = fh.read(16)
            if len(head) < 16:
                raise ValueError("truncated")
            bo = "<" if head[:2] == b"II" else (">" if head[:2] == b"MM" else None)
            if bo is None:
                raise ValueError("not a TIFF")
            ver = struct.unpack(bo + "H", head[2:4])[0]
            if ver == 42:                       # classic: 4-byte offsets
                big, esz, ofmt = False, 12, "I"
                off = struct.unpack(bo + "I", head[4:8])[0]
            elif ver == 43:                     # BigTIFF: 8-byte offsets
                # Real DEMs cross the 4 GB structure limit — SRTM mosaics are
                # routinely BigTIFF — and refusing to read them would leave the
                # operator with an elevation file of unknown extent, which is
                # the exact blind spot this inventory exists to remove.
                if struct.unpack(bo + "H", head[4:6])[0] != 8:
                    raise ValueError("BigTIFF with unsupported offset size")
                big, esz, ofmt = True, 20, "Q"
                off = struct.unpack(bo + "Q", head[8:16])[0]
            else:
                raise ValueError("unknown TIFF version %d" % ver)
            d["bigtiff"] = big
            fh.seek(off)
            n = struct.unpack(bo + ("Q" if big else "H"),
                              fh.read(8 if big else 2))[0]
            entries = fh.read(esz * n)
            tags = {}
            for i in range(n):
                e = entries[esz * i:esz * (i + 1)]
                if big:
                    tag, typ, cnt = struct.unpack(bo + "HHQ", e[:12])
                    val = e[12:20]
                else:
                    tag, typ, cnt = struct.unpack(bo + "HHI", e[:8])
                    val = e[8:12]
                tags[tag] = (typ, cnt, val)

            def get(tag):
                if tag not in tags:
                    return None
                typ, cnt, raw = tags[tag]
                size = _TSIZE.get(typ, 0) * cnt
                if size == 0:
                    return None
                if size <= len(raw):
                    data = raw[:size]
                else:
                    fh.seek(struct.unpack(bo + ofmt, raw)[0])
                    data = fh.read(size)
                code = {1: "B", 2: "s", 3: "H", 4: "I", 5: "II", 8: "h", 9: "i",
                        11: "f", 12: "d", 16: "Q", 17: "q"}.get(typ)
                if code is None:
                    return None
                if typ == 5:
                    v = struct.unpack(bo + "%dI" % (2 * cnt), data)
                    return [v[i] / v[i + 1] if v[i + 1] else 0.0
                            for i in range(0, len(v), 2)]
                if typ == 2:
                    return data.split(b"\0")[0].decode("ascii", "replace")
                return list(struct.unpack(bo + "%d%s" % (cnt, code), data))

            w = (get(_T_WIDTH) or [0])[0]
            h = (get(_T_HEIGHT) or [0])[0]
            d["width"], d["height"] = int(w), int(h)
            bits = get(_T_BITS)
            d["bits"] = int(bits[0]) if bits else 0
            scale = get(_T_PIXSCALE)
            tie = get(_T_TIEPOINT)
            xf = get(_T_TRANSFORM)
            keys = get(_T_GEOKEYS)
            d["epsg"] = _epsg(keys)
            if scale and tie and len(tie) >= 6:
                sx, sy = float(scale[0]), float(scale[1])
                west = float(tie[3]) - float(tie[0]) * sx
                north = float(tie[4]) + float(tie[1]) * sy
                east, south = west + w * sx, north - h * sy
                d["px"] = sx
            elif xf and len(xf) >= 16:
                sx, sy = float(xf[0]), float(-xf[5])
                west, north = float(xf[3]), float(xf[7])
                east, south = west + w * sx, north - h * sy
                d["px"] = sx
            else:
                raise ValueError("no geographic tags — this TIFF is not georeferenced")
            if d["epsg"] == 3857 or abs(west) > 360 or abs(north) > 180:
                west, south = _merc2ll(west, south)
                east, north = _merc2ll(east, north)
                d["reprojected"] = "3857"
            d.update(west=west, south=south, east=east, north=north, ok=True)
    except Exception as e:
        d["error"] = str(e)[:120]
    return d


def _epsg(keys):
    """GeoKeyDirectory -> the EPSG code, if it states one."""
    if not keys or len(keys) < 4:
        return 0
    n = keys[3]
    for i in range(n):
        o = 4 + 4 * i
        if o + 3 >= len(keys):
            break
        kid, loc, cnt, val = keys[o], keys[o + 1], keys[o + 2], keys[o + 3]
        if kid in (2048, 3072) and loc == 0:
            return int(val)
    return 0


def _merc2ll(x, y):
    lon = x / 20037508.34 * 180.0
    lat = y / 20037508.34 * 180.0
    lat = 180.0 / math.pi * (2.0 * math.atan(math.exp(lat * math.pi / 180.0)) - math.pi / 2.0)
    return lon, lat


def read_adf(dirpath):
    """
    An Arc/Info binary grid — a directory, not a file.

    Its bounds live in dblbnd.adf as four big-endian doubles, which is the only
    part anyone needs to know whether the coverage is the right one.
    """
    d = {"path": dirpath, "name": os.path.basename(dirpath.rstrip("/")),
         "ok": False, "error": "", "kind": "adf"}
    try:
        d["bytes"] = sum(os.path.getsize(os.path.join(dirpath, f))
                         for f in os.listdir(dirpath)
                         if os.path.isfile(os.path.join(dirpath, f)))
        with open(os.path.join(dirpath, "dblbnd.adf"), "rb") as fh:
            w, s, e, n = struct.unpack(">4d", fh.read(32))
        if abs(w) > 360:
            w, s = _merc2ll(w, s)
            e, n = _merc2ll(e, n)
            d["reprojected"] = "3857"
        d.update(west=w, south=s, east=e, north=n, ok=True)
    except Exception as e:
        d["error"] = str(e)[:120]
    return d


def scan_dem(path):
    """Every elevation source under a directory, with its extent."""
    out = []
    if not path or not os.path.isdir(path):
        return out
    for name in sorted(os.listdir(path)):
        p = os.path.join(path, name)
        if os.path.isdir(p):
            if os.path.exists(os.path.join(p, "dblbnd.adf")):
                out.append(read_adf(p))
        elif name.lower().endswith((".tif", ".tiff")):
            out.append(read_geotiff(p))
    return out


# ──────────────────────────────── self test ─────────────────────────────────
def _selftest():
    a = [[1, 5], [10, 12]]
    b = [[3, 11]]
    assert rl_and(a, b) == [[3, 5], [10, 11]], rl_and(a, b)
    assert rl_sub(a, b) == [[1, 2], [12, 12]], rl_sub(a, b)
    assert rl_sub(b, a) == [[6, 9]], rl_sub(b, a)
    assert rl_len(a) == 8
    assert rl_from([4, 5, 6, 9, 10, 1]) == [[1, 1], [4, 6], [9, 10]]
    assert rl_clip(a, 4, 10) == [[4, 5], [10, 10]]
    assert rl_and(a, []) == [] and rl_sub(a, []) == a
    assert rl_norm([[5, 6], [1, 3], [4, 4]]) == [[1, 6]]
    # geometry round trip
    for z in (12, 16, 18):
        for lon, lat in ((51.4, 33.2), (-0.1, 51.5)):
            x, y = lon2tile(lon, z), lat2tile(lat, z)
            assert abs(tile2lon(x, z) - lon) < 1e-6
            assert abs(tile2lat(y, z) - lat) < 1e-6
    h = {"zooms": {"18": {"cols": {"10": [[100, 109]]}, "n": 10, "ext": ".png",
                          "mean_bytes": 1000, "odd": []}}}
    u = {"zooms": {"18": {"cols": {"10": [[100, 104]]}, "n": 5, "ext": ".png",
                          "mean_bytes": 1000, "odd": []}}}
    c = compare(h, u)
    assert c["both"] == 5 and c["missing"] == 5 and abs(c["pct"] - 50.0) < 1e-9, c
    assert missing_paths(h, u) == ["18/10/%d.png" % y for y in range(105, 110)]
    assert derive(h, u, "and")["n"] == 5
    assert derive(h, u, "sub")["n"] == 5
    assert derive(u, h, "sub")["n"] == 0
    # a column the other side does not have at all must survive a subtraction
    h2 = {"zooms": {"18": {"cols": {"7": [[1, 3]], "10": [[100, 109]]}, "n": 13,
                           "ext": ".png", "mean_bytes": 1, "odd": []}}}
    assert derive(h2, u, "sub")["n"] == 8, derive(h2, u, "sub")
    assert derive(h2, u, "and")["n"] == 5
    print("map_index selftest OK")


def _fix_meta(root, only=None):
    """
    Rewrite metadata.json from the tiles present. Used by the provisioner.

    The deployment copies the station's metadata.json alongside the tiles it
    actually sends, and it does not send them all — so a unit that receives
    only z18 gets a file claiming z16..z19. Nothing errors; the loader clamps
    to a range three quarters of which is not there. Deriving the file on the
    unit, from the unit, is the only version that cannot be wrong.
    """
    idx = cached_scan(root)       # after a copy only the columns it wrote to are listed again
    if not idx["ok"]:
        print("map_index: %s" % idx["error"])
        return 1
    meta = derive_meta(idx, idx.get("meta"), only)
    path = os.path.join(root, "metadata.json")
    if os.path.exists(path):
        try:
            os.replace(path, path + ".bak")
        except OSError:
            pass
    with open(path + ".tmp", "w", encoding="utf-8") as fh:
        json.dump(meta, fh, ensure_ascii=False, indent=1)
        fh.flush()
        os.fsync(fh.fileno())
    os.replace(path + ".tmp", path)
    print("metadata.json: minzoom=%s maxzoom=%s  (%s tiles on disk: z%s)"
          % (meta["minzoom"], meta["maxzoom"], idx["n"],
             ",".join(sorted(idx["zooms"], key=int))))
    return 0


def dem_sources(paths):
    """The DEM the config names may be one file or a folder of them."""
    out, seen = [], set()
    for p in paths:
        if not p or p in seen:
            continue
        seen.add(p)
        if os.path.isdir(p):
            out += scan_dem(p)
        elif os.path.isfile(p):
            out.append(read_geotiff(p))
    return out


def _station_dem(d):
    """The DEM fields BASIR Station reads: name, size and bbox [west, south, east, north]."""
    p = d.get("path") or ""
    d.setdefault("name", os.path.basename(p.rstrip("/")))
    try:
        d.setdefault("size", os.path.getsize(p) if os.path.isfile(p) else None)
    except OSError:
        d.setdefault("size", None)
    if d.get("ok") and all(k in d for k in ("west", "south", "east", "north")):
        d["bbox"] = [d["west"], d["south"], d["east"], d["north"]]
    return d


def cached_scan(root):
    """scan(), remembered on the board column by column: a 7.8-million-tile tree takes minutes to
    stat, and a copy changes only the columns it wrote to. A column is listed again only when its
    folder's mtime changed (which adding, removing or renaming a tile does); metadata.json and the
    free space are always read fresh."""
    import hashlib
    cdir = os.path.expanduser("~/.cache/basir_station")
    cfile = os.path.join(cdir, "map_cols_%s.json" % hashlib.md5(root.encode()).hexdigest()[:12])
    cache = {}
    try:
        with open(cfile) as fh:
            c = json.load(fh)
        if c.get("format") == FORMAT and c.get("root") == root:
            cache = c.get("cols") or {}
    except (OSError, ValueError, KeyError, AttributeError):
        cache = {}
    new = {}
    idx = scan(root, cache=cache, new_cache=new)
    idx["cached"] = bool(cache) and idx.get("rescanned", 0) == 0
    if idx.get("ok") and new != cache:
        try:
            os.makedirs(cdir, exist_ok=True)
            with open(cfile + ".tmp", "w") as fh:
                json.dump({"format": FORMAT, "root": root, "cols": new}, fh, separators=(",", ":"))
            os.replace(cfile + ".tmp", cfile)
        except OSError:
            pass
    return idx


def inventory(root, dems):
    """What BASIR Station reads: the exact index, metadata faults, the metadata this tree should
    have, and the DEM extents. One JSON object on stdout."""
    idx = cached_scan(root)
    out = {"format": FORMAT, "index": idx, "meta_faults": [], "derived_meta": None,
           "dem": [_station_dem(d) for d in dem_sources(dems)]}
    if idx.get("ok"):
        out["meta_faults"] = meta_faults(idx)
        out["derived_meta"] = derive_meta(idx, idx.get("meta"))
    return out


if __name__ == "__main__":
    import sys
    if len(sys.argv) > 1 and sys.argv[1] == "--selftest":
        _selftest()
    elif len(sys.argv) > 2 and sys.argv[1] == "--inventory":
        json.dump(inventory(sys.argv[2], sys.argv[3:]), sys.stdout, separators=(",", ":"))
    elif len(sys.argv) > 2 and sys.argv[1] == "--fix-meta":
        only = None
        if len(sys.argv) > 4 and sys.argv[3] == "--zooms":
            only = sorted(set(int(z) for z in sys.argv[4].split(",") if z.strip().isdigit()))
        sys.exit(_fix_meta(sys.argv[2], only or None))
    elif len(sys.argv) > 1:
        i = scan(sys.argv[1])
        print(json.dumps({k: v for k, v in i.items() if k != "zooms"}, indent=1)[:800])
        for z, zi in sorted(i["zooms"].items(), key=lambda kv: int(kv[0])):
            print(" z%-3s %9d tiles  %7.2f GB  x[%d..%d] y[%d..%d]  %s"
                  % (z, zi["n"], zi["bytes"] / 1e9, zi["x0"], zi["x1"],
                     zi["y0"], zi["y1"], zi["ext"]))
        print(" wire: %d bytes" % len(to_wire(i)))
        for f in meta_faults(i):
            print(" FAULT: %s %s" % (f["code"], f.get("z", f.get("text", ""))))
