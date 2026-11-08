// The ground-control page's data outside React: the trails (bounded, typed arrays in web-mercator
// coordinates, so drawing thousands of points is two multiplies each), the follow / heading-up
// rules, and small helpers. Views arrive ten times a second; nothing here re-renders anything.

import type { GroundView, LiveView, TrailPt } from "./types";

const MAX_LAT = 85.0511287798;

/** Web-mercator x, y in [0, 1] (Leaflet's EPSG:3857, divided by the world size). */
export function mercX(lon: number): number {
  return (lon + 180) / 360;
}
export function mercY(lat: number): number {
  const p = (Math.max(-MAX_LAT, Math.min(MAX_LAT, lat)) * Math.PI) / 180;
  return 0.5 - Math.log(Math.tan(Math.PI / 4 + p / 2)) / (2 * Math.PI);
}

/** One trail: times and positions, oldest first; when full the oldest quarter goes. */
export class Trail {
  n = 0;
  t: Float64Array;
  x: Float64Array;
  y: Float64Array;
  lat: Float64Array;
  lon: Float64Array;
  /** 1: the line starts again here (a jump in time). */
  brk: Uint8Array;
  constructor(readonly cap: number) {
    this.t = new Float64Array(cap);
    this.x = new Float64Array(cap);
    this.y = new Float64Array(cap);
    this.lat = new Float64Array(cap);
    this.lon = new Float64Array(cap);
    this.brk = new Uint8Array(cap);
  }
  push(t: number, lat: number, lon: number, brk = false) {
    if (!Number.isFinite(lat) || !Number.isFinite(lon)) return;
    if (this.n >= this.cap) {
      const drop = Math.floor(this.cap / 4);
      for (const a of [this.t, this.x, this.y, this.lat, this.lon]) a.copyWithin(0, drop, this.n);
      this.brk.copyWithin(0, drop, this.n);
      this.n -= drop;
      this.brk[0] = 1;
    }
    const i = this.n++;
    this.t[i] = t;
    this.lat[i] = lat;
    this.lon[i] = lon;
    this.x[i] = mercX(lon);
    this.y[i] = mercY(lat);
    this.brk[i] = brk ? 1 : 0;
  }
  clear() {
    this.n = 0;
  }
}

export const TRAIL_CAPS = { input: 24000, match: 8000, sent: 8000, classical: 8000 };

export class Trails {
  input = new Trail(TRAIL_CAPS.input);
  match = new Trail(TRAIL_CAPS.match);
  sent = new Trail(TRAIL_CAPS.sent);
  classical = new Trail(TRAIL_CAPS.classical);
  /** Bumped on every change: the map redraws when it moved. */
  version = 0;
  private nextBreak = false;

  add(points: TrailPt[]) {
    for (const [k, t, lat, lon] of points) {
      if (k === 0) {
        this.input.push(t, lat, lon, this.nextBreak);
        this.nextBreak = false;
      } else if (k === 1) this.match.push(t, lat, lon);
      else if (k === 2) this.sent.push(t, lat, lon);
      else if (k === 3) this.classical.push(t, lat, lon);
      else if (k === 4) this.nextBreak = true;
    }
    if (points.length) this.version++;
  }
  clear() {
    this.input.clear();
    this.match.clear();
    this.sent.clear();
    this.classical.clear();
    this.nextBreak = true;
    this.version++;
  }
  /** West, south, east, north of everything kept, or null. */
  bounds(): [number, number, number, number] | null {
    let w = Infinity,
      s = Infinity,
      e = -Infinity,
      n = -Infinity;
    for (const tr of [this.input, this.match, this.sent, this.classical]) {
      for (let i = 0; i < tr.n; i++) {
        const la = tr.lat[i];
        const lo = tr.lon[i];
        if (la < s) s = la;
        if (la > n) n = la;
        if (lo < w) w = lo;
        if (lo > e) e = lo;
      }
    }
    return Number.isFinite(w) ? [w, s, e, n] : null;
  }
  get size() {
    return this.input.n + this.match.n + this.sent.n + this.classical.n;
  }
}

const trails = new Map<string, Trails>();

/** The trails of a source (a board key, `replay:<id>`); made on first use. */
export function trailsFor(key: string): Trails {
  let t = trails.get(key);
  if (!t) {
    t = new Trails();
    trails.set(key, t);
  }
  return t;
}

export function dropTrails(key: string) {
  trails.delete(key);
}

/** A view's trail points into its source's trails (cleared first when the view starts over). */
export function takeTrail(key: string, view: LiveView) {
  const g = view.ground;
  if (!g) return;
  const t = trailsFor(key);
  if (g.reset) t.clear();
  if (g.trail?.length) t.add(g.trail);
}

// ───────────────────────────── follow and heading-up ─────────────────────────────

export interface Follow {
  /** Keep the aircraft in the middle. */
  on: boolean;
  /** While following, turn the map so the aircraft's heading points up. */
  headingUp: boolean;
}

/** Any pan or zoom by the user lets go of the aircraft; heading-up stays the user's choice for next time. */
export function afterUserGesture(f: Follow): Follow {
  return f.on ? { ...f, on: false } : f;
}

/** The map's turn (deg, clockwise positive) for this state and heading. */
export function mapRotation(f: Follow, heading: number | null | undefined): number {
  if (!f.on || !f.headingUp || heading == null || !Number.isFinite(heading)) return 0;
  return -heading;
}

/** b - a in (-180, 180]: the short way round. */
export function angleDelta(a: number, b: number): number {
  let d = (((b - a) % 360) + 540) % 360 - 180;
  if (d === -180) d = 180;
  return d;
}

/** One step of a turn towards `target` that keeps up with it within ~`tau` seconds, never the long way. */
export function easeAngle(current: number, target: number, dt: number, tau = 0.25): number {
  const d = angleDelta(current, target);
  if (Math.abs(d) < 0.05) return target;
  const k = 1 - Math.exp(-Math.max(0, dt) / tau);
  return current + d * k;
}

/** One animation frame of the map turning toward `want` (degrees, -180..180): eased the short way,
 *  and exactly there once close, so a map turned back north ends at 0 and not at a few hundredths. */
export function stepTurn(rot: number, want: number, dt: number): number {
  if (Math.abs(angleDelta(rot, want)) <= 1e-6) return rot;
  const r = ((((easeAngle(rot, want, dt, 0.3) + 180) % 360) + 360) % 360) - 180;
  return Math.abs(r) < 1e-6 ? 0 : r;
}

// ───────────────────────────── staleness ─────────────────────────────

/** Seconds after which a value of the view counts as old. */
export const STALE = { frame: 2.5, fix: 3, link: 2, view: 1.5 };

/** How old the frame on screen is, counting the time since the view itself arrived. */
export function frameAge(g: GroundView | null | undefined, viewAge: number): number | null {
  const a = g?.frame?.age_s;
  return a == null ? null : a + Math.max(0, viewAge);
}

/** Metres per screen pixel at a latitude and (fractional) zoom of 256 px tiles. */
export function metresPerPixel(lat: number, zoom: number): number {
  return (156543.03392804097 * Math.cos((lat * Math.PI) / 180)) / 2 ** zoom;
}
