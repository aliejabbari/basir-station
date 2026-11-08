// The tiles of a region, exactly as the core counts them (`maps::region_tiles`): the page uses it to
// show live how many z18 tiles, km² and bytes an area means while it is drawn, and the browser demo
// compares with it. A test (`npm run test:region`) checks it against the core's own output
// (fixtures/areas/raster_cases.json).

import type { AreaShape, LatLon, Region, Runs } from "./types";

export type Cols = Map<number, Runs>;
type P = [number, number];

const EQUATOR_M = 40075016.6855785;
const MAX_LAT = 85.05112877980659;
const EARTH_R = 6378137;

/** Within a millionth of a tile of a tile edge is on the edge (`maps::snap`). */
const snap = (v: number) => {
  const r = Math.round(v);
  return Math.abs(v - r) < 1e-6 ? r : v;
};

/** [lat, lon] -> fractional tile coordinates at zoom z. */
export function tileXY(p: LatLon, z: number): P {
  const n = 2 ** z;
  const r = (Math.min(MAX_LAT, Math.max(-MAX_LAT, p[0])) * Math.PI) / 180;
  const x = ((p[1] + 180) / 360) * n;
  const y = ((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * n;
  return [snap(x), snap(y)];
}

export function tileToLatLon(q: P, z: number): LatLon {
  const n = 2 ** z;
  const lon = (q[0] / n) * 360 - 180;
  const lat = (Math.atan(Math.sinh(Math.PI - (2 * Math.PI * q[1]) / n)) * 180) / Math.PI;
  return [lat, lon];
}

export const kmInTiles = (km: number, lat: number, z: number) => (km * 1000 * 2 ** z) / (EQUATOR_M * Math.cos((Math.min(MAX_LAT, Math.max(-MAX_LAT, lat)) * Math.PI) / 180));

interface Edge {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

const yAt = (e: Edge, x: number) => (x <= e.x0 ? e.y0 : x >= e.x1 ? e.y1 : e.y0 + ((e.y1 - e.y0) * (x - e.x0)) / (e.x1 - e.x0));

function pushRun(out: Runs, lo: number, hi: number) {
  const l = out[out.length - 1];
  if (l && lo <= l[1] + 1) l[1] = Math.max(l[1], hi);
  else out.push([lo, hi]);
}

function normalise(raw: Cols): Cols {
  const out: Cols = new Map();
  for (const x of [...raw.keys()].sort((a, b) => a - b)) {
    const rs = raw.get(x)!.slice().sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    const m: Runs = [];
    for (const r of rs) pushRun(m, r[0], r[1]);
    if (m.length) out.set(x, m);
  }
  return out;
}

/** `maps::raster_rings`: tiles whose open square meets the even-odd fill of the rings (tile units). */
export function rasterRings(rings: P[][], n: number): Cols {
  const edges: Edge[] = [];
  for (const ring of rings) {
    const pts = ring.filter((p) => Number.isFinite(p[0]) && Number.isFinite(p[1]));
    if (pts.length > 1 && pts[0][0] === pts[pts.length - 1][0] && pts[0][1] === pts[pts.length - 1][1]) pts.pop();
    if (pts.length < 2) continue;
    for (let i = 0; i < pts.length; i++) {
      const a = pts[i];
      const b = pts[(i + 1) % pts.length];
      if (a[0] === b[0] && a[1] === b[1]) continue;
      edges.push(a[0] <= b[0] ? { x0: a[0], y0: a[1], x1: b[0], y1: b[1] } : { x0: b[0], y0: b[1], x1: a[0], y1: a[1] });
    }
  }
  const out: Cols = new Map();
  if (!edges.length) return out;
  edges.sort((a, b) => a.x0 - b.x0);
  const xmin = edges[0].x0;
  const xmax = edges.reduce((m, e) => Math.max(m, e.x1), -Infinity);
  if (xmax <= 0 || xmin >= n) return out;
  const c0 = Math.max(0, Math.floor(xmin));
  const c1 = Math.min(n - 1, Math.max(0, Math.ceil(xmax) - 1));
  let next = 0;
  let active: Edge[] = [];
  for (let c = c0; c <= c1; c++) {
    const lo = c;
    const hi = c + 1;
    const xm = c + 0.5;
    while (next < edges.length && edges[next].x0 < hi) active.push(edges[next++]);
    active = active.filter((e) => e.x1 > lo);
    if (!active.length) continue;
    const ivs: P[] = [];
    const cross: number[] = [];
    for (const e of active) {
      if (e.x0 === e.x1) ivs.push([Math.min(e.y0, e.y1), Math.max(e.y0, e.y1)]);
      else {
        const ya = yAt(e, Math.max(e.x0, lo));
        const yb = yAt(e, Math.min(e.x1, hi));
        ivs.push([Math.min(ya, yb), Math.max(ya, yb)]);
      }
      if (e.x0 <= xm && xm < e.x1) cross.push(yAt(e, xm));
    }
    ivs.sort((a, b) => a[0] - b[0]);
    cross.sort((a, b) => a - b);
    const merged: P[] = [];
    for (const [a, b] of ivs) {
      const m = merged[merged.length - 1];
      if (m && a <= m[1]) m[1] = Math.max(m[1], b);
      else merged.push([a, b]);
    }
    const spans: P[] = [];
    for (let i = 0; i < merged.length; i++) {
      const [a, b] = merged[i];
      if (i > 0) {
        const ym = (merged[i - 1][1] + a) / 2;
        let k = 0;
        while (k < cross.length && cross[k] < ym) k++;
        if (k % 2 === 1 && spans.length) {
          spans[spans.length - 1][1] = b;
          continue;
        }
      }
      spans.push([a, b]);
    }
    const runs: Runs = [];
    for (const [a, b] of spans) {
      let t0: number;
      let t1: number;
      if (b > a) {
        t0 = Math.floor(a);
        t1 = Math.ceil(b) - 1;
      } else if (a % 1 !== 0) {
        t0 = t1 = Math.floor(a);
      } else continue;
      t0 = Math.max(0, t0);
      t1 = Math.min(n - 1, t1);
      if (t0 > t1) continue;
      pushRun(runs, t0, t1);
    }
    if (runs.length) out.set(c, runs);
  }
  return out;
}

function hull(pts: P[]): P[] {
  const p = [...pts].sort((a, b) => a[0] - b[0] || a[1] - b[1]).filter((q, i, a) => i === 0 || q[0] !== a[i - 1][0] || q[1] !== a[i - 1][1]);
  if (p.length < 3) return p;
  const cross = (o: P, a: P, b: P) => (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
  const lower: P[] = [];
  for (const q of p) {
    while (lower.length >= 2 && cross(lower[lower.length - 2], lower[lower.length - 1], q) <= 0) lower.pop();
    lower.push(q);
  }
  const upper: P[] = [];
  for (let i = p.length - 1; i >= 0; i--) {
    const q = p[i];
    while (upper.length >= 2 && cross(upper[upper.length - 2], upper[upper.length - 1], q) <= 0) upper.pop();
    upper.push(q);
  }
  lower.pop();
  upper.pop();
  return [...lower, ...upper];
}

const DISK_SIDES = 24;

function disk(c: P, r: number): P[] {
  const rr = r / Math.cos(Math.PI / DISK_SIDES);
  const out: P[] = [];
  for (let i = 0; i < DISK_SIDES; i++) {
    const a = ((i + 0.5) * 2 * Math.PI) / DISK_SIDES;
    out.push([c[0] + rr * Math.cos(a), c[1] + rr * Math.sin(a)]);
  }
  return out;
}

/** The capsules (tile units) that make the area within `km` of a path, one per segment. */
export function capsulePolys(points: LatLon[], km: number, z: number, closed: boolean): P[][] {
  const pts = points.map((p) => ({ t: tileXY(p, z), lat: p[0] }));
  if (!pts.length) return [];
  if (pts.length === 1) return [disk(pts[0].t, kmInTiles(km, pts[0].lat, z))];
  const out: P[][] = [];
  const m = closed ? pts.length : pts.length - 1;
  for (let i = 0; i < m; i++) {
    const a = pts[i];
    const b = pts[(i + 1) % pts.length];
    const r = Math.max(kmInTiles(km, a.lat, z), kmInTiles(km, b.lat, z));
    out.push(hull([...disk(a.t, r), ...disk(b.t, r)]));
  }
  return out;
}

function addAll(raw: Cols, c: Cols) {
  for (const [x, rs] of c) {
    const e = raw.get(x);
    if (e) e.push(...rs.map((r) => [r[0], r[1]] as [number, number]));
    else raw.set(x, rs.map((r) => [r[0], r[1]] as [number, number]));
  }
}

function polygonCols(rings: LatLon[][], bufferKm: number, z: number): Cols {
  const n = 2 ** z;
  const raw = rasterRings(
    rings.map((r) => r.map((p) => tileXY(p, z))),
    n,
  );
  if (bufferKm > 0) {
    for (const ring of rings) {
      const pts = ring.slice();
      if (pts.length > 1 && pts[0][0] === pts[pts.length - 1][0] && pts[0][1] === pts[pts.length - 1][1]) pts.pop();
      for (const c of capsulePolys(pts, bufferKm, z, true)) addAll(raw, rasterRings([c], n));
    }
  }
  return normalise(raw);
}

function corridorCols(points: LatLon[], km: number, z: number): Cols {
  const raw: Cols = new Map();
  for (const c of capsulePolys(points, Math.max(0, km), z, false)) addAll(raw, rasterRings([c], 2 ** z));
  return normalise(raw);
}

export const lon2tile = (lon: number, z: number) => Math.min(2 ** z - 1, Math.max(0, Math.floor(((lon + 180) / 360) * 2 ** z)));
export const lat2tile = (lat: number, z: number) => {
  const r = (lat * Math.PI) / 180;
  return Math.min(2 ** z - 1, Math.max(0, Math.floor(((1 - Math.log(Math.tan(r) + 1 / Math.cos(r)) / Math.PI) / 2) * 2 ** z)));
};

/** Column -> runs of the tiles a region holds at zoom z (null: the whole map). */
export function regionCols(region: Region, z: number): Cols | null {
  switch (region.kind) {
    case "all":
      return null;
    case "box": {
      const m: Cols = new Map();
      const [w, s, e, n] = region.bbox;
      const xa = lon2tile(w, z);
      const xb = lon2tile(e, z);
      const ya = lat2tile(n, z);
      const yb = lat2tile(s, z);
      for (let x = Math.min(xa, xb); x <= Math.max(xa, xb); x++) m.set(x, [[Math.min(ya, yb), Math.max(ya, yb)]]);
      return m;
    }
    case "polygon":
      return polygonCols(region.rings, region.buffer_km ?? 0, z);
    case "corridor":
      return corridorCols(region.points, region.km, z);
    case "multi": {
      const raw: Cols = new Map();
      for (const p of region.parts) {
        const c = regionCols(p, z);
        if (!c) return null;
        addAll(raw, c);
      }
      return normalise(raw);
    }
    case "route": {
      const m: Cols = new Map();
      const r = region.ring;
      const max = 2 ** z - 1;
      let last: [number, number] | null = null;
      for (const [lat, lon] of region.points) {
        const tx = lon2tile(lon, z);
        const ty = lat2tile(lat, z);
        const steps = last ? Math.max(Math.abs(tx - last[0]), Math.abs(ty - last[1])) : 0;
        for (let s = 0; s <= steps; s++) {
          const cx = last && steps ? last[0] + Math.trunc(((tx - last[0]) * s) / steps) : tx;
          const cy = last && steps ? last[1] + Math.trunc(((ty - last[1]) * s) / steps) : ty;
          for (let x = Math.max(0, cx - r); x <= Math.min(max, cx + r); x++) {
            const rs = m.get(x) ?? [];
            rs.push([Math.max(0, cy - r), Math.min(max, cy + r)]);
            m.set(x, rs);
          }
        }
        last = [tx, ty];
      }
      return normalise(m);
    }
  }
}

// ─── selections ───

export function shapeRegion(s: AreaShape): Region {
  if (s.kind === "polygon") return { kind: "polygon", rings: s.rings, buffer_km: s.buffer_km };
  if (s.kind === "corridor") return { kind: "corridor", points: s.points, km: s.km };
  return { kind: "box", bbox: s.bbox };
}

/** `areas::region_of`: one shape's region, several as their union. */
export function selectionRegion(shapes: AreaShape[]): Region | null {
  if (!shapes.length) return null;
  if (shapes.length === 1) return shapeRegion(shapes[0]);
  return { kind: "multi", parts: shapes.map(shapeRegion) };
}

export const colsCount = (c: Cols) => {
  let n = 0;
  for (const rs of c.values()) for (const r of rs) n += r[1] - r[0] + 1;
  return n;
};

/** Ground area of a set of tiles, km² (exact on the sphere: a column strip between two latitudes). */
export function colsAreaKm2(c: Cols, z: number): number {
  const n = 2 ** z;
  const dl = (2 * Math.PI) / n;
  const lat = (y: number) => Math.atan(Math.sinh(Math.PI - (2 * Math.PI * y) / n));
  let a = 0;
  for (const rs of c.values()) for (const r of rs) a += Math.sin(lat(r[0])) - Math.sin(lat(r[1] + 1));
  return (EARTH_R * EARTH_R * dl * a) / 1e6;
}

/** West, south, east, north of a set of tiles. */
export function colsBBox(c: Cols, z: number): [number, number, number, number] | null {
  if (!c.size) return null;
  const xs = [...c.keys()];
  let y0 = Infinity;
  let y1 = -Infinity;
  for (const rs of c.values()) {
    y0 = Math.min(y0, rs[0][0]);
    y1 = Math.max(y1, rs[rs.length - 1][1]);
  }
  const nw = tileToLatLon([Math.min(...xs), y0], z);
  const se = tileToLatLon([Math.max(...xs) + 1, y1 + 1], z);
  return [nw[1], se[0], se[1], nw[0]];
}

/** Share of a set of tiles whose square lies inside a west, south, east, north box (a DEM's extent). */
export function coveredBy(c: Cols, z: number, bbox: [number, number, number, number]): number {
  const total = colsCount(c);
  if (!total) return 1;
  const [w, s, e, nn] = bbox;
  const [bx0, by0] = tileXY([nn, w], z);
  const [bx1, by1] = tileXY([s, e], z);
  let inside = 0;
  for (const [x, rs] of c) {
    if (x < bx0 || x + 1 > bx1) continue;
    for (const r of rs) {
      const lo = Math.max(r[0], Math.ceil(by0));
      const hi = Math.min(r[1], Math.floor(by1) - 1);
      if (hi >= lo) inside += hi - lo + 1;
    }
  }
  return inside / total;
}

/** The outline a shape covers beyond its own line (buffer, corridor) as [lat, lon] rings, to draw. */
export function zoneRings(s: AreaShape): LatLon[][] {
  const z = 18;
  const polys = s.kind === "corridor" ? capsulePolys(s.points, s.km, z, false) : s.kind === "polygon" && s.buffer_km > 0 ? s.rings.flatMap((r) => capsulePolys(r, s.buffer_km, z, true)) : [];
  return polys.map((p) => p.map((q) => tileToLatLon(q, z)));
}

/** Length of a path, km (haversine). */
export function pathKm(points: LatLon[]): number {
  let d = 0;
  for (let i = 1; i < points.length; i++) {
    const [a, b] = [points[i - 1], points[i]];
    const la1 = (a[0] * Math.PI) / 180;
    const la2 = (b[0] * Math.PI) / 180;
    const h = Math.sin((la2 - la1) / 2) ** 2 + Math.cos(la1) * Math.cos(la2) * Math.sin((((b[1] - a[1]) * Math.PI) / 180) / 2) ** 2;
    d += 2 * 6371.0088 * Math.asin(Math.sqrt(h));
  }
  return d;
}
