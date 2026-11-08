import "leaflet/dist/leaflet.css";

import clsx from "clsx";
import L from "leaflet";
import { Crosshair, Eraser, Layers as LayersIcon, Maximize2, Minus, Navigation2, Plus } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";

import { afterUserGesture, mapRotation, STALE, stepTurn, trailsFor, type Follow } from "../../lib/ground";
import type { GroundView } from "../../lib/types";
import { draw, lerpPose, poseOf, type Layers, type Pose } from "./overlay";

export interface GroundMapLabels {
  follow: string;
  unfollow: string;
  headingUp: string;
  northUp: string;
  fit: string;
  clear: string;
  zoomIn: string;
  zoomOut: string;
  tiles: string;
  satellite: string;
  north: string;
}

interface Props {
  /** Whose trails (a board key, `replay:<id>`). */
  sourceKey: string;
  view: GroundView | null;
  /** Seconds since `view` arrived. */
  viewAge: () => number;
  /** BASIR's own z18 tiles (URL template), or null. */
  tiles: string | null;
  /** Satellite imagery for every zoom (Station's cached basemap), or null. */
  basemap: string | null;
  follow: Follow;
  onFollow: (f: Follow) => void;
  layers: Layers;
  /** Where the HUD covers the map, so a fit leaves it free. */
  hud: { side: "left" | "right"; width: number };
  labels: GroundMapLabels;
}

const DEFAULT_CENTER: [number, number] = [33.9, 51.57];

/** A tile that is not there (outside BASIR's map, no internet) leaves the page: an empty image moved
 *  every frame still costs the webview a layer. */
const hideTile = (e: L.TileErrorEvent) => {
  e.tile.style.display = "none";
};

/** The map turned by `deg` (0: north up); a turned map's tiles overlap by a pixel (styles.css). */
function turn(rotor: HTMLElement, deg: number) {
  rotor.style.transform = deg === 0 ? "none" : `rotate(${deg}deg)`;
  rotor.classList.toggle("gcs-turned", deg !== 0);
}

/**
 * The ground-control map. Leaflet draws the tiles inside a square "rotor" as large as the viewport's
 * diagonal, so the whole viewport stays covered when heading-up turns it; one canvas over the tiles
 * draws everything BASIR reports (overlay.ts). The aircraft and its footprint ease from one frame to
 * the next over the frames' own interval; following pans the map under them every animation frame.
 * Any pan or zoom by the user lets go of the aircraft (and turns the map back north-up first, so the
 * gesture means what it looks like).
 */
export function GroundMap({ sourceKey, view, viewAge, tiles, basemap, follow, onFollow, layers, hud, labels }: Props) {
  const viewport = useRef<HTMLDivElement>(null);
  const rotor = useRef<HTMLDivElement>(null);
  const host = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const map = useRef<L.Map | null>(null);
  const [useTiles, setUseTiles] = useState(true);
  const [ready, setReady] = useState(false);

  // everything the animation loop reads, without re-rendering
  const st = useRef({
    view: null as GroundView | null,
    frameIndex: null as number | null,
    from: null as Pose | null,
    to: null as Pose | null,
    t0: 0,
    dur: 0,
    shown: null as Pose | null,
    rot: 0,
    follow,
    layers,
    dirty: true,
    positioned: false,
    blend: 1,
    blendFrom: null as L.LatLng | null,
    blendT0: 0,
    lastDraw: 0,
    drawMs: 0,
    trailVersion: -1,
    viewAge,
    key: sourceKey,
    raf: 0,
    lastT: 0,
    fitTo: null as null | ((b: [number, number, number, number]) => void),
  });
  st.current.follow = follow;
  st.current.layers = layers;
  st.current.viewAge = viewAge;
  // the map and its listeners are made once: they reach the newest callback through a ref
  const onFollowRef = useRef(onFollow);
  onFollowRef.current = onFollow;

  const gesture = useCallback(() => {
    const s = st.current;
    if (s.rot !== 0 && rotor.current) {
      // north-up before Leaflet reads the event: a drag in a turned map would move the other way
      s.rot = 0;
      turn(rotor.current, 0);
    }
    if (s.follow.on) onFollowRef.current(afterUserGesture(s.follow));
  }, []);

  // the map, once
  useEffect(() => {
    if (!host.current || map.current) return;
    const m = L.map(host.current, {
      zoomControl: false,
      attributionControl: false,
      minZoom: 3,
      maxZoom: 21,
      zoomSnap: 0.25,
      zoomDelta: 0.5,
      wheelPxPerZoomLevel: 90,
      fadeAnimation: false,
      // a zoom is instant: the drawing and the tiles always show the same view (no animation to keep in step)
      zoomAnimation: false,
    });
    m.setView(DEFAULT_CENTER, 12);
    map.current = m;
    const mark = () => {
      st.current.dirty = true;
    };
    m.on("move zoom resize viewreset", mark);
    m.on("dragstart", gesture);
    setReady(true);
    return () => {
      m.remove();
      map.current = null;
    };
  }, [gesture]);

  // the viewport's size: the rotor is its diagonal, centred; the canvas follows the rotor
  useEffect(() => {
    const vp = viewport.current;
    const r = rotor.current;
    const c = canvas.current;
    if (!vp || !r || !c) return;
    const fit = () => {
      const w = vp.clientWidth;
      const h = vp.clientHeight;
      const d = Math.ceil(Math.hypot(w, h)) + 2;
      r.style.width = `${d}px`;
      r.style.height = `${d}px`;
      r.style.left = `${(w - d) / 2}px`;
      r.style.top = `${(h - d) / 2}px`;
      // the rotor's canvas is large: at most ~2600 px a side, so a HiDPI screen does not cost 20 MP a frame
      const dpr = Math.min(2, window.devicePixelRatio || 1, 2600 / d);
      c.width = Math.round(d * dpr);
      c.height = Math.round(d * dpr);
      c.style.width = `${d}px`;
      c.style.height = `${d}px`;
      map.current?.invalidateSize({ pan: false });
      st.current.dirty = true;
    };
    fit();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(fit) : null;
    ro?.observe(vp);
    return () => ro?.disconnect();
  }, []);

  // user gestures that Leaflet does not report as a drag
  useEffect(() => {
    const r = rotor.current;
    if (!r) return;
    const down = () => {
      if (st.current.rot !== 0) gesture();
    };
    const zoomish = () => gesture();
    const key = (e: KeyboardEvent) => {
      if (["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight", "+", "-", "=", "_"].includes(e.key)) gesture();
    };
    const touch = (e: TouchEvent) => {
      if (e.touches.length > 1 || st.current.rot !== 0) gesture();
    };
    r.addEventListener("pointerdown", down, true);
    r.addEventListener("wheel", zoomish, { capture: true, passive: true });
    r.addEventListener("dblclick", zoomish, true);
    r.addEventListener("keydown", key, true);
    r.addEventListener("touchstart", touch, { capture: true, passive: true });
    return () => {
      r.removeEventListener("pointerdown", down, true);
      r.removeEventListener("wheel", zoomish, true);
      r.removeEventListener("dblclick", zoomish, true);
      r.removeEventListener("keydown", key, true);
      r.removeEventListener("touchstart", touch, true);
    };
  }, [gesture]);

  // the imagery: Station's cached satellite under everything, BASIR's own tiles over it from z16 (its
  // map is z18; Station makes the z16 and z17 tiles from it, so a screen is ~50 tiles, not ~600)
  useEffect(() => {
    const m = map.current;
    if (!m || !basemap) return;
    const l = L.tileLayer(basemap, { subdomains: "0123", maxZoom: 21, maxNativeZoom: 20, keepBuffer: 3 }).addTo(m);
    l.on("tileerror", hideTile);
    l.bringToBack();
    return () => {
      l.remove();
    };
  }, [basemap, ready]);
  useEffect(() => {
    const m = map.current;
    if (!m || !tiles || !useTiles) return;
    const l = L.tileLayer(tiles, { minZoom: 16, maxZoom: 21, maxNativeZoom: 18, keepBuffer: 2 }).addTo(m);
    l.on("tileerror", hideTile);
    return () => {
      l.remove();
    };
  }, [tiles, useTiles, ready]);

  // a new source: its own trails, and the map goes to it
  useEffect(() => {
    const s = st.current;
    s.key = sourceKey;
    s.positioned = false;
    s.frameIndex = null;
    s.from = s.to = s.shown = null;
    s.dirty = true;
  }, [sourceKey]);

  // a new view: the next pose to ease to
  useEffect(() => {
    const s = st.current;
    s.view = view;
    s.dirty = true;
    const f = view?.frame;
    if (!f) {
      s.to = s.from = s.shown = null;
      s.frameIndex = null;
      return;
    }
    if (f.index === s.frameIndex) {
      if (s.to) s.to = { ...s.to, footprint: f.footprint ?? null, axis: f.axis ?? null };
      return;
    }
    const next = poseOf(view)!;
    const prev = s.shown ?? s.to;
    const step = f.step_s ?? null;
    const near = prev ? Math.abs(prev.pos[0] - next.pos[0]) + Math.abs(prev.pos[1] - next.pos[1]) < 0.02 : false;
    s.frameIndex = f.index;
    s.from = prev && near && step != null ? prev : next;
    s.to = next;
    s.t0 = performance.now() / 1000;
    s.dur = step != null && near ? Math.min(Math.max(step, 0.05), 0.3) : 0;
  }, [view]);

  // follow switched on: glide to the aircraft, then stay on it
  useEffect(() => {
    const s = st.current;
    if (follow.on && map.current) {
      // a drag's inertia may still be moving the map: it stops, the glide starts from here
      map.current.stop();
      s.blend = 0;
      s.blendFrom = map.current.getCenter();
      s.blendT0 = performance.now() / 1000;
    }
    s.dirty = true;
  }, [follow.on]);

  // the animation loop
  useEffect(() => {
    let alive = true;
    const loop = () => {
      if (!alive) return;
      const s = st.current;
      s.raf = requestAnimationFrame(loop);
      const m = map.current;
      const c = canvas.current;
      const r = rotor.current;
      if (!m || !c || !r) return;
      const now = performance.now() / 1000;
      // pan, turn and draw in the same frame, so the drawing never lags the tiles; at 60 a second while a
      // picture costs little, else 30
      if (now - s.lastDraw < (s.drawMs < 6 ? 0.012 : 0.03)) return;
      const dt = s.lastT ? Math.min(0.1, now - s.lastT) : 0;
      s.lastT = now;
      // the pose of this instant
      let pose: Pose | null = null;
      let easing = false;
      if (s.to) {
        if (s.from && s.dur > 0) {
          const k = Math.min(1, (now - s.t0) / s.dur);
          pose = lerpPose(s.from, s.to, k);
          easing = k < 1;
        } else pose = s.to;
      }
      s.shown = pose;
      // first data of a source: there
      if (pose && !s.positioned) {
        const tr = trailsFor(s.key);
        const b = tr.size > 50 ? tr.bounds() : null;
        if (b && !s.follow.on) {
          fitTo(b);
        } else {
          m.setView([pose.pos[0], pose.pos[1]], Math.max(m.getZoom(), 16), { animate: false });
        }
        s.positioned = true;
        // already there: no glide from wherever the map stood before
        s.blend = 1;
      }
      // following: the aircraft in the middle (gliding there first)
      let moving = false;
      if (pose && s.follow.on) {
        let target = L.latLng(pose.pos[0], pose.pos[1]);
        if (s.blend < 1 && s.blendFrom) {
          s.blend = Math.min(1, (now - s.blendT0) / 0.35);
          const k = 1 - (1 - s.blend) ** 3;
          target = L.latLng(s.blendFrom.lat + (target.lat - s.blendFrom.lat) * k, s.blendFrom.lng + (target.lng - s.blendFrom.lng) * k);
          moving = s.blend < 1;
        }
        const size = m.getSize();
        const cp = m.latLngToContainerPoint(target);
        const off = L.point(cp.x - size.x / 2, cp.y - size.y / 2);
        if (Math.abs(off.x) >= 0.5 || Math.abs(off.y) >= 0.5) {
          if (Math.abs(off.x) > size.x || Math.abs(off.y) > size.y) m.setView(target, m.getZoom(), { animate: false });
          else m.panBy(off, { animate: false });
          s.dirty = true;
        }
      }
      // heading-up: the map turns under a following aircraft, the short way round
      const rot = stepTurn(s.rot, mapRotation(s.follow, pose?.yaw), dt);
      if (rot !== s.rot) {
        s.rot = rot;
        turn(r, s.rot);
        moving = true;
        s.dirty = true;
      }
      const tr = trailsFor(s.key);
      if (tr.version !== s.trailVersion) {
        s.trailVersion = tr.version;
        s.dirty = true;
      }
      if (!(s.dirty || easing || moving)) return;
      const ctx = c.getContext("2d");
      if (!ctx) return;
      const stale = !!s.view?.frame?.stale || (!s.view?.replay && s.viewAge() > STALE.view);
      const t0 = performance.now();
      draw(ctx, m, { view: s.view, pose, stale, trails: tr, layers: s.layers }, c.width / Math.max(1, c.clientWidth || c.width));
      s.drawMs = 0.8 * s.drawMs + 0.2 * (performance.now() - t0);
      s.lastDraw = now;
      s.dirty = false;
    };
    const fitTo = (b: [number, number, number, number]) => {
      const m = map.current;
      const vp = viewport.current;
      if (!m || !vp) return;
      const size = m.getSize();
      const w = vp.clientWidth;
      const h = vp.clientHeight;
      const padX = (size.x - w) / 2 + 48;
      const padY = (size.y - h) / 2 + 56;
      const [west, south, east, north] = b;
      const bounds = L.latLngBounds([south, west], [north, east]).pad(0.05);
      const hudPad = hud.width + 24;
      m.fitBounds(bounds, {
        paddingTopLeft: [padX + (hud.side === "left" ? hudPad : 0), padY],
        paddingBottomRight: [padX + (hud.side === "right" ? hudPad : 0), padY + 40],
        maxZoom: 18,
        animate: false,
      });
    };
    st.current.fitTo = fitTo;
    st.current.raf = requestAnimationFrame(loop);
    return () => {
      alive = false;
      cancelAnimationFrame(st.current.raf);
    };
  }, [hud.side, hud.width]);

  const fitTrail = () => {
    const s = st.current;
    const b = trailsFor(s.key).bounds();
    if (s.follow.on) onFollow({ ...s.follow, on: false });
    s.rot = 0;
    if (rotor.current) turn(rotor.current, 0);
    if (b) s.fitTo?.(b);
    else if (s.shown && map.current) map.current.setView([s.shown.pos[0], s.shown.pos[1]], 16, { animate: false });
    s.dirty = true;
  };
  const clearTrail = () => {
    trailsFor(st.current.key).clear();
    st.current.dirty = true;
  };
  const zoom = (d: number) => {
    gesture();
    const m = map.current;
    if (m) m.setZoom(m.getZoom() + d);
  };

  const btn = (on: boolean) =>
    clsx(
      "flex size-9 items-center justify-center rounded-lg border shadow-sm transition-colors",
      on ? "border-accent/70 bg-accent text-accent-fg" : "border-white/10 bg-[#0b1118]/85 text-[#dbe5ef] hover:border-white/25 hover:bg-[#121a24]/95",
    );
  const rot = follow.on && follow.headingUp ? mapRotation(follow, view?.frame?.yaw) : 0;
  return (
    <div ref={viewport} className="absolute inset-0 overflow-hidden bg-[#070b10]">
      <div ref={rotor} className="absolute" dir="ltr" style={{ transformOrigin: "50% 50%" }}>
        <div ref={host} className="absolute inset-0" style={{ background: "#070b10" }} />
        <canvas ref={canvas} className="pointer-events-none absolute inset-0 z-[450]" aria-hidden />
      </div>
      <div className="absolute end-3 top-3 z-[600] flex flex-col gap-1.5" data-ground-tools>
        <button className={btn(follow.on)} onClick={() => onFollow({ ...follow, on: !follow.on })} title={follow.on ? labels.unfollow : labels.follow} aria-label={follow.on ? labels.unfollow : labels.follow} aria-pressed={follow.on} data-follow>
          <Crosshair className="size-[18px]" />
        </button>
        <button
          className={btn(follow.headingUp)}
          onClick={() => onFollow({ ...follow, headingUp: !follow.headingUp })}
          title={follow.headingUp ? labels.northUp : labels.headingUp}
          aria-label={follow.headingUp ? labels.northUp : labels.headingUp}
          aria-pressed={follow.headingUp}
          data-heading-up
        >
          {/* while the map is turned, this arrow points north */}
          <Navigation2 className="size-[17px] transition-transform" style={rot !== 0 ? { transform: `rotate(${rot}deg)` } : undefined} />
        </button>
        <div className="h-1" />
        <button className={btn(false)} onClick={() => zoom(0.5)} title={labels.zoomIn} aria-label={labels.zoomIn}>
          <Plus className="size-[18px]" />
        </button>
        <button className={btn(false)} onClick={() => zoom(-0.5)} title={labels.zoomOut} aria-label={labels.zoomOut}>
          <Minus className="size-[18px]" />
        </button>
        <div className="h-1" />
        <button className={btn(false)} onClick={fitTrail} title={labels.fit} aria-label={labels.fit} data-fit>
          <Maximize2 className="size-[16px]" />
        </button>
        <button className={btn(false)} onClick={clearTrail} title={labels.clear} aria-label={labels.clear} data-clear>
          <Eraser className="size-[16px]" />
        </button>
        {tiles && (
          <button className={btn(useTiles)} onClick={() => setUseTiles(!useTiles)} title={useTiles ? labels.tiles : labels.satellite} aria-label={labels.tiles} aria-pressed={useTiles}>
            <LayersIcon className="size-[16px]" />
          </button>
        )}
      </div>
    </div>
  );
}
