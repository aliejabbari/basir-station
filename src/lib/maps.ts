// Tile arithmetic for the map page: the same run-length index the core compares, read here only to
// draw it (cell fill per screen tile) and to pick real tiles as the imagery under the coverage.

import type { Region, Runs, TileIndex, ZoomCompare, ZoomIndex } from "./types";

export const tile2lon = (x: number, z: number) => (x / 2 ** z) * 360 - 180;
export const tile2lat = (y: number, z: number) => {
  const n = Math.PI - (2 * Math.PI * y) / 2 ** z;
  return (Math.atan(Math.sinh(n)) * 180) / Math.PI;
};
export const lon2tile = (lon: number, z: number) => Math.min(2 ** z - 1, Math.max(0, Math.floor(((lon + 180) / 360) * 2 ** z)));
export const lat2tile = (lat: number, z: number) => {
  const r = (lat * Math.PI) / 180;
  return Math.min(2 ** z - 1, Math.max(0, Math.floor(((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * 2 ** z)));
};
/** Metres per pixel. */
export const gsd = (z: number, lat: number) => (156543.033928 * Math.cos((lat * Math.PI) / 180)) / 2 ** z;

/** Column lookup with numeric keys (the JSON keys are strings). */
export type Cols = Map<number, Runs>;
export function colsOf(z: ZoomIndex | null | undefined): Cols {
  const m: Cols = new Map();
  if (!z) return m;
  for (const [k, v] of Object.entries(z.cols)) m.set(Number(k), v);
  return m;
}

export const rlLen = (rs: Runs) => rs.reduce((a, r) => a + r[1] - r[0] + 1, 0);

export function rlAnd(a: Runs, b: Runs): Runs {
  const out: Runs = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const lo = Math.max(a[i][0], b[j][0]);
    const hi = Math.min(a[i][1], b[j][1]);
    if (lo <= hi) out.push([lo, hi]);
    if (a[i][1] < b[j][1]) i++;
    else j++;
  }
  return out;
}

export function rlSub(a: Runs, b: Runs): Runs {
  const out: Runs = [];
  let j = 0;
  for (const r of a) {
    let lo = r[0];
    const hi = r[1];
    while (j < b.length && b[j][1] < lo) j++;
    let k = j;
    let done = false;
    while (k < b.length && b[k][0] <= hi) {
      if (b[k][0] > lo) out.push([lo, b[k][0] - 1]);
      if (b[k][1] >= hi) {
        done = true;
        break;
      }
      lo = b[k][1] + 1;
      k++;
    }
    if (!done && lo <= hi) out.push([lo, hi]);
  }
  return out;
}

/** Tiles of each row band [y0 + i*k, y0 + (i+1)*k) a column holds, for c bands. */
function bandCounts(rs: Runs | undefined, y0: number, k: number, c: number, into: Float64Array, offset: number) {
  if (!rs) return;
  const yEnd = y0 + k * c - 1;
  for (const r of rs) {
    let lo = Math.max(r[0], y0);
    const hi = Math.min(r[1], yEnd);
    while (lo <= hi) {
      const band = Math.floor((lo - y0) / k);
      const bandEnd = y0 + (band + 1) * k - 1;
      const top = Math.min(hi, bandEnd);
      into[offset + band] += top - lo + 1;
      lo = top + 1;
    }
  }
}

export interface CellGrid {
  /** Cells per side. */
  c: number;
  /** Data tiles per cell side. */
  k: number;
  a: Float64Array;
  b: Float64Array;
  both: Float64Array;
}

/**
 * Fill of a screen tile (zd, tx, ty) by the data tiles of zoom zData of two sides, as a grid of
 * cells (row-major). For zd >= zData the screen tile lies inside one data tile.
 */
export function cellGrid(zd: number, tx: number, ty: number, zData: number, a: Cols, b: Cols | null, maxCells = 32): CellGrid {
  if (zd >= zData) {
    const s = 2 ** (zd - zData);
    const x = Math.floor(tx / s);
    const y = Math.floor(ty / s);
    const has = (cols: Cols | null) => (cols?.get(x) ?? []).some((r) => r[0] <= y && y <= r[1]);
    const ha = has(a) ? 1 : 0;
    const hb = has(b) ? 1 : 0;
    return { c: 1, k: 1, a: Float64Array.of(ha), b: Float64Array.of(hb), both: Float64Array.of(ha && hb ? 1 : 0) };
  }
  const span = 2 ** (zData - zd);
  const c = Math.min(span, maxCells);
  const k = span / c;
  const x0 = tx * span;
  const y0 = ty * span;
  const ga = new Float64Array(c * c);
  const gb = new Float64Array(c * c);
  const gboth = new Float64Array(c * c);
  const col = new Float64Array(c);
  for (let x = x0; x < x0 + span; x++) {
    const ra = a.get(x);
    const rb = b?.get(x);
    if (!ra && !rb) continue;
    const cx = Math.floor((x - x0) / k);
    if (ra) {
      col.fill(0);
      bandCounts(ra, y0, k, c, col, 0);
      for (let i = 0; i < c; i++) ga[i * c + cx] += col[i];
    }
    if (rb) {
      col.fill(0);
      bandCounts(rb, y0, k, c, col, 0);
      for (let i = 0; i < c; i++) gb[i * c + cx] += col[i];
    }
    if (ra && rb) {
      col.fill(0);
      bandCounts(rlAnd(ra, rb), y0, k, c, col, 0);
      for (let i = 0; i < c; i++) gboth[i * c + cx] += col[i];
    }
  }
  return { c, k, a: ga, b: gb, both: gboth };
}

/** An existing data tile inside [x0, x1] x [y0, y1], as close to its centre as there is. */
export function nearestTile(cols: Cols, x0: number, x1: number, y0: number, y1: number): [number, number] | null {
  const cx = Math.floor((x0 + x1) / 2);
  const cy = Math.floor((y0 + y1) / 2);
  const half = Math.max(cx - x0, x1 - cx);
  let best: [number, number] | null = null;
  let bestD = Infinity;
  for (let d = 0; d <= half; d++) {
    for (const x of d === 0 ? [cx] : [cx - d, cx + d]) {
      if (x < x0 || x > x1) continue;
      const rs = cols.get(x);
      if (!rs) continue;
      for (const r of rs) {
        const lo = Math.max(r[0], y0);
        const hi = Math.min(r[1], y1);
        if (lo > hi) continue;
        const y = Math.min(hi, Math.max(lo, cy));
        const dist = d * d + (y - cy) * (y - cy);
        if (dist < bestD) {
          bestD = dist;
          best = [x, y];
        }
      }
    }
    if (best && d * d >= bestD) break;
  }
  return best;
}

/** West, south, east, north of an index at one zoom. */
export function extentOf(z: number, zi: ZoomIndex | null | undefined): [number, number, number, number] | null {
  if (!zi || zi.n === 0) return null;
  return [tile2lon(zi.x0, z), tile2lat(zi.y1 + 1, z), tile2lon(zi.x1 + 1, z), tile2lat(zi.y0, z)];
}

export const zoomsOf = (idx: TileIndex | null | undefined) =>
  Object.keys(idx?.zooms ?? {})
    .map(Number)
    .filter((z) => (idx?.zooms[String(z)]?.n ?? 0) > 0)
    .sort((a, b) => a - b);

// ─── the core's comparison, for the browser demo only ───

function regionCols(region: Region, z: number): Cols | null {
  if (region.kind === "all") return null;
  const m: Cols = new Map();
  if (region.kind === "box") {
    const [w, s, e, n] = region.bbox;
    const xa = lon2tile(w, z);
    const xb = lon2tile(e, z);
    const ya = lat2tile(n, z);
    const yb = lat2tile(s, z);
    for (let x = Math.min(xa, xb); x <= Math.max(xa, xb); x++) m.set(x, [[Math.min(ya, yb), Math.max(ya, yb)]]);
    return m;
  }
  const r = region.ring;
  let last: [number, number] | null = null;
  for (const [lat, lon] of region.points) {
    const tx = lon2tile(lon, z);
    const ty = lat2tile(lat, z);
    // filled between points, one step per tile, as the core does
    const steps = last ? Math.max(Math.abs(tx - last[0]), Math.abs(ty - last[1])) : 0;
    for (let s = 0; s <= steps; s++) {
      const cx = last && steps ? last[0] + Math.trunc(((tx - last[0]) * s) / steps) : tx;
      const cy = last && steps ? last[1] + Math.trunc(((ty - last[1]) * s) / steps) : ty;
      for (let x = cx - r; x <= cx + r; x++) {
        const rs = m.get(x) ?? [];
        rs.push([cy - r, cy + r]);
        m.set(x, rs);
      }
    }
    last = [tx, ty];
  }
  for (const [x, rs] of m) {
    rs.sort((p, q) => p[0] - q[0]);
    const merged: Runs = [];
    for (const q of rs) {
      const last = merged[merged.length - 1];
      if (last && q[0] <= last[1] + 1) last[1] = Math.max(last[1], q[1]);
      else merged.push([q[0], q[1]]);
    }
    m.set(x, merged);
  }
  return m;
}

const clip = (c: Cols, reg: Cols | null): Cols => {
  if (!reg) return c;
  const out: Cols = new Map();
  for (const [x, rs] of c) {
    const r = reg.get(x);
    if (!r) continue;
    const a = rlAnd(rs, r);
    if (a.length) out.set(x, a);
  }
  return out;
};
const count = (c: Cols) => [...c.values()].reduce((a, r) => a + rlLen(r), 0);
const sub = (a: Cols, b: Cols): Cols => {
  const out: Cols = new Map();
  for (const [x, rs] of a) {
    const r = b.has(x) ? rlSub(rs, b.get(x)!) : rs;
    if (r.length) out.set(x, r);
  }
  return out;
};
const and = (a: Cols, b: Cols): Cols => {
  const out: Cols = new Map();
  for (const [x, rs] of a) {
    if (!b.has(x)) continue;
    const r = rlAnd(rs, b.get(x)!);
    if (r.length) out.set(x, r);
  }
  return out;
};

export function compare(source: TileIndex, target: TileIndex | null, region: Region): ZoomCompare[] {
  const zs = new Set([...zoomsOf(source), ...zoomsOf(target)]);
  return [...zs]
    .sort((a, b) => a - b)
    .map((z) => {
      const reg = regionCols(region, z);
      const s = source.zooms[String(z)];
      const sc = clip(colsOf(s), reg);
      const tc = clip(colsOf(target?.zooms[String(z)]), reg);
      const miss = sub(sc, tc);
      const mean = s && s.n ? s.bytes / s.n : 0;
      const wanted = reg ? count(reg) : null;
      return {
        z,
        wanted,
        source: count(sc),
        target: count(tc),
        both: count(and(sc, tc)),
        missing: count(miss),
        missing_bytes: Math.round(count(miss) * mean),
        extra: count(sub(tc, sc)),
        nowhere: reg ? Math.max(0, (wanted ?? 0) - count(sc) - count(sub(tc, sc))) : null,
      };
    });
}

/** The ground width of one tile at a zoom and latitude, metres. */
export const tileMeters = (z: number, lat: number) => 256 * gsd(z, lat);

/** `Region::Route`'s ring for a corridor reaching `km` from the route on each side (whole tiles, up). */
export const ringFor = (km: number, z: number, lat: number) => Math.max(1, Math.ceil((km * 1000) / tileMeters(z, lat)));

/**
 * The outline of a route corridor exactly as the core counts it (`maps::region_tiles`): every tile
 * within `ring` tiles of the route, in tile space. One convex polygon per leg (the hull of the two
 * end squares), as [lat, lon] rings; drawn together they are the corridor.
 */
export function corridorRings(points: [number, number][], ring: number, z: number): [number, number][][] {
  const n = 2 ** z;
  const sq = (p: [number, number]): [number, number][] => {
    const tx = Math.floor(((p[1] + 180) / 360) * n);
    const r = (p[0] * Math.PI) / 180;
    const ty = Math.floor(((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * n);
    const [x0, x1, y0, y1] = [tx - ring, tx + ring + 1, ty - ring, ty + ring + 1];
    return [
      [x0, y0],
      [x1, y0],
      [x1, y1],
      [x0, y1],
    ];
  };
  const toLatLon = (q: [number, number]): [number, number] => [tile2lat(Math.min(n, Math.max(0, q[1])), z), tile2lon(Math.min(n, Math.max(0, q[0])), z)];
  const out: [number, number][][] = [];
  if (points.length === 1) out.push(sq(points[0]).map(toLatLon));
  for (let i = 1; i < points.length; i++) out.push(hull([...sq(points[i - 1]), ...sq(points[i])]).map(toLatLon));
  return out;
}

/** Convex hull (monotone chain), counter-clockwise. */
function hull(pts: [number, number][]): [number, number][] {
  const p = [...pts].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const cross = (o: [number, number], a: [number, number], b: [number, number]) => (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
  const lower: [number, number][] = [];
  for (const q of p) {
    while (lower.length >= 2 && cross(lower[lower.length - 2], lower[lower.length - 1], q) <= 0) lower.pop();
    lower.push(q);
  }
  const upper: [number, number][] = [];
  for (const q of p.reverse()) {
    while (upper.length >= 2 && cross(upper[upper.length - 2], upper[upper.length - 1], q) <= 0) upper.pop();
    upper.push(q);
  }
  return [...lower.slice(0, -1), ...upper.slice(0, -1)];
}
