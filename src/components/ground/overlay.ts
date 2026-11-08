// The ground-control map's drawing: one canvas over the Leaflet map, in container pixels, redrawn
// whole on every change. Trails are typed arrays in web-mercator units (ground.ts), so a point costs
// two multiplies; points closer than a pixel and a half to the last one drawn are skipped.
//
// What is drawn, bottom to top, few colours and thin lines:
//   Masih search square and crop cell (blue, dashed), the trails (input white, matched amber,
//   classical violet, sent green), the camera footprint (cyan) and its optical axis point, the raw and
//   corrected match (amber ring and dot), the classical fix (violet square), the sent fix (green
//   diamond) with its sigma circle, the error vector from the fix's own input (white dashed), and the
//   aircraft (white arrow at BASIR's input position, turned to its heading).

import type { Map as LMap } from "leaflet";

import { mercX, mercY, metresPerPixel, type Trail, type Trails } from "../../lib/ground";
import type { GroundView, LL } from "../../lib/types";

export const COLORS = {
  input: "#ffffff",
  camera: "#22d3ee",
  match: "#fbbf24",
  sent: "#34d399",
  classical: "#a78bfa",
  search: "#60a5fa",
  halo: "rgba(5, 9, 14, 0.55)",
  stale: "#9aabbd",
};

/** The moving part of a frame, eased from one frame to the next. */
export interface Pose {
  pos: LL;
  yaw: number | null;
  footprint: [LL, LL, LL, LL] | null;
  axis: LL | null;
}

export interface Layers {
  trail: boolean;
  footprint: boolean;
  match: boolean;
  sent: boolean;
  classical: boolean;
  search: boolean;
}

export const ALL_LAYERS: Layers = { trail: true, footprint: true, match: true, sent: true, classical: true, search: true };

export interface DrawInput {
  view: GroundView | null;
  pose: Pose | null;
  /** Old data: the aircraft and its footprint are drawn grey. */
  stale: boolean;
  trails: Trails | null;
  layers: Layers;
}

const lerp = (a: number, b: number, k: number) => a + (b - a) * k;

export function lerpPose(a: Pose, b: Pose, k: number): Pose {
  if (k >= 1) return b;
  const ll = (p: LL, q: LL): LL => [lerp(p[0], q[0], k), lerp(p[1], q[1], k)];
  let yaw = b.yaw;
  if (a.yaw != null && b.yaw != null) {
    const d = ((((b.yaw - a.yaw) % 360) + 540) % 360) - 180;
    yaw = (a.yaw + d * k + 360) % 360;
  }
  return {
    pos: ll(a.pos, b.pos),
    yaw,
    footprint: a.footprint && b.footprint ? [ll(a.footprint[0], b.footprint[0]), ll(a.footprint[1], b.footprint[1]), ll(a.footprint[2], b.footprint[2]), ll(a.footprint[3], b.footprint[3])] : b.footprint,
    axis: a.axis && b.axis ? ll(a.axis, b.axis) : b.axis,
  };
}

export function poseOf(g: GroundView | null | undefined): Pose | null {
  const f = g?.frame;
  if (!f) return null;
  return { pos: f.pos, yaw: f.yaw ?? null, footprint: f.footprint ?? null, axis: f.axis ?? null };
}

/** Container pixels of web-mercator units for the map's view at the time of the call. */
export function projector(map: LMap) {
  const zoom = map.getZoom();
  const size = map.getSize();
  const c = map.project(map.getCenter(), zoom);
  const w = 256 * 2 ** zoom;
  const ox = size.x / 2 - c.x;
  const oy = size.y / 2 - c.y;
  return {
    zoom,
    w,
    ox,
    oy,
    x: (mx: number) => mx * w + ox,
    y: (my: number) => my * w + oy,
    ll: (p: LL): [number, number] => [mercX(p[1]) * w + ox, mercY(p[0]) * w + oy],
  };
}

type Proj = ReturnType<typeof projector>;

function polyline(ctx: CanvasRenderingContext2D, tr: Trail, p: Proj, wpx: number, hpx: number) {
  const m = 64;
  ctx.beginPath();
  let px = 0,
    py = 0,
    pt = 0,
    pin = false,
    has = false,
    lx = 0,
    ly = 0;
  for (let i = 0; i < tr.n; i++) {
    const x = tr.x[i] * p.w + p.ox;
    const y = tr.y[i] * p.w + p.oy;
    const t = tr.t[i];
    const inside = x > -m && x < wpx + m && y > -m && y < hpx + m;
    // a break, a long silence or a jump back in time starts the line again
    const cut = !has || tr.brk[i] === 1 || t - pt > 10 || t < pt;
    if (cut) {
      ctx.moveTo(x, y);
      lx = x;
      ly = y;
    } else if (inside || pin) {
      // a segment on screen, or entering or leaving it
      if (!pin) {
        ctx.moveTo(px, py);
        lx = px;
        ly = py;
      }
      if (!inside || i === tr.n - 1 || Math.abs(x - lx) + Math.abs(y - ly) >= 1.5) {
        ctx.lineTo(x, y);
        lx = x;
        ly = y;
      }
    }
    px = x;
    py = y;
    pt = t;
    pin = inside;
    has = true;
  }
}

function dots(ctx: CanvasRenderingContext2D, tr: Trail, p: Proj, r: number, wpx: number, hpx: number) {
  ctx.beginPath();
  let lx = -1e9,
    ly = -1e9;
  for (let i = 0; i < tr.n; i++) {
    const x = tr.x[i] * p.w + p.ox;
    const y = tr.y[i] * p.w + p.oy;
    if (x < -8 || y < -8 || x > wpx + 8 || y > hpx + 8) continue;
    if (Math.abs(x - lx) < 1 && Math.abs(y - ly) < 1) continue;
    ctx.moveTo(x + r, y);
    ctx.arc(x, y, r, 0, Math.PI * 2);
    lx = x;
    ly = y;
  }
  ctx.fill();
}

function stroke(ctx: CanvasRenderingContext2D, color: string, width: number, halo = true) {
  if (halo) {
    ctx.strokeStyle = COLORS.halo;
    ctx.lineWidth = width + 2;
    ctx.stroke();
  }
  ctx.strokeStyle = color;
  ctx.lineWidth = width;
  ctx.stroke();
}

function arrow(ctx: CanvasRenderingContext2D, x: number, y: number, deg: number, color: string) {
  ctx.save();
  ctx.translate(x, y);
  ctx.rotate((deg * Math.PI) / 180);
  ctx.beginPath();
  ctx.moveTo(0, -11);
  ctx.lineTo(7.5, 8);
  ctx.lineTo(0, 3.5);
  ctx.lineTo(-7.5, 8);
  ctx.closePath();
  ctx.fillStyle = color;
  ctx.strokeStyle = "rgba(5, 9, 14, 0.9)";
  ctx.lineWidth = 1.6;
  ctx.lineJoin = "round";
  ctx.fill();
  ctx.stroke();
  ctx.restore();
}

/** Draw everything; `dpr` the canvas's device pixel ratio. */
export function draw(ctx: CanvasRenderingContext2D, map: LMap, d: DrawInput, dpr: number) {
  const cw = ctx.canvas.width / dpr;
  const ch = ctx.canvas.height / dpr;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, cw, ch);
  const g = d.view;
  const p = projector(map);
  const L = d.layers;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";

  // Masih: the square the spiral covers this lap, and this frame's crop
  const m = g?.masih;
  if (L.search && m?.home && m.reach_m) {
    const mpp = metresPerPixel(m.home[0], p.zoom);
    const [hx, hy] = p.ll(m.home);
    const r = m.reach_m / mpp;
    ctx.beginPath();
    ctx.rect(hx - r, hy - r, 2 * r, 2 * r);
    ctx.setLineDash([6, 5]);
    stroke(ctx, COLORS.search, 1.25);
    ctx.setLineDash([]);
    if (m.cell && m.roi_m) {
      const [cx, cy] = p.ll(m.cell);
      const h = m.roi_m / mpp / 2;
      ctx.beginPath();
      ctx.rect(cx - h, cy - h, 2 * h, 2 * h);
      ctx.fillStyle = "rgba(96, 165, 250, 0.08)";
      ctx.fill();
      stroke(ctx, COLORS.search, 1);
    }
  }

  // trails
  const tr = d.trails;
  if (tr && L.trail) {
    polyline(ctx, tr.input, p, cw, ch);
    ctx.globalAlpha = 0.85;
    stroke(ctx, "rgba(255, 255, 255, 0.62)", 1.25);
    ctx.globalAlpha = 1;
  }
  if (tr && L.classical && tr.classical.n) {
    ctx.fillStyle = "rgba(167, 139, 250, 0.7)";
    dots(ctx, tr.classical, p, 1.7, cw, ch);
  }
  if (tr && L.match && tr.match.n) {
    ctx.fillStyle = "rgba(251, 191, 36, 0.7)";
    dots(ctx, tr.match, p, 1.6, cw, ch);
  }
  if (tr && L.sent && tr.sent.n) {
    ctx.fillStyle = "rgba(52, 211, 153, 0.85)";
    dots(ctx, tr.sent, p, 2.1, cw, ch);
  }

  const pose = d.pose;
  const grey = d.stale;
  // the camera's footprint and its optical axis on the ground
  if (pose?.footprint && L.footprint) {
    ctx.beginPath();
    pose.footprint.forEach((c, i) => {
      const [x, y] = p.ll(c);
      if (i === 0) ctx.moveTo(x, y);
      else ctx.lineTo(x, y);
    });
    ctx.closePath();
    ctx.fillStyle = grey ? "rgba(154, 171, 189, 0.06)" : "rgba(34, 211, 238, 0.07)";
    ctx.fill();
    stroke(ctx, grey ? COLORS.stale : COLORS.camera, 1.5);
    if (pose.axis) {
      const [x, y] = p.ll(pose.axis);
      ctx.beginPath();
      ctx.moveTo(x - 5, y);
      ctx.lineTo(x + 5, y);
      ctx.moveTo(x, y - 5);
      ctx.lineTo(x, y + 5);
      stroke(ctx, grey ? COLORS.stale : COLORS.camera, 1.25);
    }
  }

  // this frame's match: raw (before the attitude correction) and corrected
  const f = g?.frame;
  if (f && L.match && !grey) {
    if (f.raw && f.est) {
      const [ax, ay] = p.ll(f.raw);
      const [bx, by] = p.ll(f.est);
      ctx.beginPath();
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
      ctx.setLineDash([2, 3]);
      stroke(ctx, COLORS.match, 1, false);
      ctx.setLineDash([]);
    }
    if (f.raw) {
      const [x, y] = p.ll(f.raw);
      ctx.beginPath();
      ctx.arc(x, y, 4.5, 0, Math.PI * 2);
      stroke(ctx, COLORS.match, 1.5);
    }
    if (f.est) {
      const [x, y] = p.ll(f.est);
      ctx.beginPath();
      ctx.arc(x, y, 3.6, 0, Math.PI * 2);
      ctx.fillStyle = COLORS.match;
      ctx.fill();
      ctx.strokeStyle = COLORS.halo;
      ctx.lineWidth = 1;
      ctx.stroke();
    }
  }

  // the newest classical fix, while it is recent
  const c = g?.classical;
  if (c && L.classical && c.behind_s < 6) {
    const [x, y] = p.ll(c.pos);
    ctx.globalAlpha = c.behind_s < 2 ? 1 : 0.55;
    ctx.beginPath();
    ctx.rect(x - 4, y - 4, 8, 8);
    if (c.kind === "filter") {
      ctx.fillStyle = COLORS.classical;
      ctx.fill();
    }
    stroke(ctx, COLORS.classical, 1.5);
    ctx.globalAlpha = 1;
  }

  // the fix that went to the autopilot, its expected error, and the error vector from its own input
  const s = g?.sent;
  if (s && L.sent) {
    const fade = s.age_s < 1.5 ? 1 : s.age_s > 6 ? 0.35 : 1 - ((s.age_s - 1.5) / 4.5) * 0.65;
    const [x, y] = p.ll(s.pos);
    ctx.globalAlpha = fade;
    if (s.sigma_m && s.sigma_m > 0) {
      const r = s.sigma_m / metresPerPixel(s.pos[0], p.zoom);
      if (r > 3 && r < 5000) {
        ctx.beginPath();
        ctx.arc(x, y, r, 0, Math.PI * 2);
        ctx.fillStyle = "rgba(52, 211, 153, 0.07)";
        ctx.fill();
        if (!s.confirmed) ctx.setLineDash([4, 3]);
        stroke(ctx, "rgba(52, 211, 153, 0.85)", 1, false);
        ctx.setLineDash([]);
      }
    }
    if (s.input && (s.current || s.age_s < 1.0)) {
      const [ix, iy] = p.ll(s.input);
      const dx = x - ix,
        dy = y - iy;
      const len = Math.hypot(dx, dy);
      if (len > 8) {
        ctx.beginPath();
        ctx.moveTo(ix, iy);
        ctx.lineTo(x - (dx / len) * 6, y - (dy / len) * 6);
        ctx.setLineDash([5, 4]);
        stroke(ctx, "rgba(255, 255, 255, 0.9)", 1.25);
        ctx.setLineDash([]);
      }
    }
    ctx.save();
    ctx.translate(x, y);
    ctx.rotate(Math.PI / 4);
    ctx.beginPath();
    ctx.rect(-4.2, -4.2, 8.4, 8.4);
    ctx.fillStyle = COLORS.sent;
    ctx.fill();
    ctx.strokeStyle = "rgba(5, 9, 14, 0.9)";
    ctx.lineWidth = 1.4;
    ctx.stroke();
    ctx.restore();
    ctx.globalAlpha = 1;
  }

  // the autopilot's own position while BASIR processes no frames (Poori's TX log)
  const li = g?.live_input;
  if (li) {
    const [x, y] = p.ll(li.pos);
    ctx.beginPath();
    ctx.arc(x, y, 7, 0, Math.PI * 2);
    ctx.setLineDash([3, 3]);
    stroke(ctx, COLORS.input, 1.5);
    ctx.setLineDash([]);
  }

  // the aircraft: BASIR's input position, turned to its heading
  if (pose) {
    const [x, y] = p.ll(pose.pos);
    arrow(ctx, x, y, pose.yaw ?? 0, grey ? COLORS.stale : COLORS.input);
  }
}
