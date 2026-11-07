import "leaflet/dist/leaflet.css";

import L from "leaflet";
import { BoxSelect, Globe, Image as ImageIcon, Maximize } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { cellGrid, colsOf, nearestTile, type Cols } from "../lib/maps";
import type { ZoomIndex } from "../lib/types";

/** One copy of the map as drawn: its tiles at the shown zoom and where its imagery comes from. */
export interface Layer {
  zi: ZoomIndex | null;
  /** URL template of its tiles (`{z}/{x}/{y}`), or null. */
  imagery: string | null;
}

export interface DemBox {
  bbox: [number, number, number, number];
  side: "a" | "b";
  name: string;
}

const COL = {
  both: [45, 212, 191],
  a: [96, 165, 250],
  b: [245, 158, 11],
} as const;

/**
 * Coverage of the board's map (side a) and, if given, of another copy (side b) over the ground they
 * show. The ground is the tiles themselves: at close range the real z18 tiles, further out one real
 * tile per quarter of a screen tile, so no internet is needed. Partly filled cells are drawn partly
 * transparent: the eye is looking for holes, and rounding a cell up to "covered" hides them.
 */
export function CoverageMap({
  z,
  a,
  b,
  basemap,
  dems,
  route,
  corridor,
  box,
  onBox,
  labels,
}: {
  z: number;
  a: Layer;
  b: Layer | null;
  /** Satellite imagery under everything (URL template), or null. */
  basemap: string | null;
  dems: DemBox[];
  route: [number, number][] | null;
  /** The corridor around the route that a copy covers, as [lat, lon] rings (`corridorRings`). */
  corridor?: [number, number][][] | null;
  box: [number, number, number, number] | null;
  onBox: (bbox: [number, number, number, number] | null) => void;
  labels: { both: string; a: string; b: string; onlyA: string; imagery: string; satellite: string; select: string; fit: string; dem: string; route: string; corridor?: string };
}) {
  const host = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const cover = useRef<L.GridLayer | null>(null);
  const ground = useRef<L.GridLayer | null>(null);
  const overlays = useRef<L.LayerGroup | null>(null);
  const boxLayer = useRef<L.Rectangle | null>(null);
  const [imagery, setImagery] = useState(!basemap);
  const [satellite, setSatellite] = useState(true);
  const sat = useRef<L.TileLayer | null>(null);
  const [selecting, setSelecting] = useState(false);
  const colsA = useMemo(() => colsOf(a.zi), [a.zi]);
  const colsB = useMemo(() => (b ? colsOf(b.zi) : null), [b]);

  useEffect(() => {
    if (!host.current || map.current) return;
    const m = L.map(host.current, { zoomControl: true, attributionControl: false, minZoom: 3, maxZoom: 20, zoomSnap: 0.5, preferCanvas: true });
    m.setView([32.6, 51.7], 9);
    overlays.current = L.layerGroup().addTo(m);
    map.current = m;
    return () => {
      m.remove();
      map.current = null;
    };
  }, []);

  // fit to the data once it arrives
  const fitted = useRef(false);
  const fit = () => {
    const m = map.current;
    const zi = a.zi?.n ? a.zi : b?.zi?.n ? b.zi : null;
    if (!m || !zi) return;
    const n = 2 ** z;
    const lon = (x: number) => (x / n) * 360 - 180;
    const lat = (y: number) => (Math.atan(Math.sinh(Math.PI - (2 * Math.PI * y) / n)) * 180) / Math.PI;
    let [x0, x1, y0, y1] = [zi.x0, zi.x1 + 1, zi.y0, zi.y1 + 1];
    if (b?.zi?.n && a.zi?.n) {
      x0 = Math.min(x0, b.zi.x0);
      x1 = Math.max(x1, b.zi.x1 + 1);
      y0 = Math.min(y0, b.zi.y0);
      y1 = Math.max(y1, b.zi.y1 + 1);
    }
    m.fitBounds([
      [lat(y1), lon(x0)],
      [lat(y0), lon(x1)],
    ]);
  };
  useEffect(() => {
    if (!fitted.current && (a.zi?.n || b?.zi?.n)) {
      fit();
      fitted.current = true;
    }
  });
  // a route that appears (a file, a recording) is shown whole, with its corridor
  const routeKey = route?.length ? `${route.length}:${route[0].join(",")}:${route[route.length - 1].join(",")}` : "";
  useEffect(() => {
    const m = map.current;
    if (!m || !route?.length) return;
    const pts = corridor?.length ? corridor.flat() : route;
    m.fitBounds(L.latLngBounds(pts.map((p) => L.latLng(p[0], p[1]))), { padding: [24, 24] });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [routeKey]);

  // satellite imagery: the ground everyone recognises, under the coverage
  useEffect(() => {
    const m = map.current;
    if (!m) return;
    sat.current?.remove();
    sat.current = null;
    if (basemap && satellite) {
      sat.current = L.tileLayer(basemap, { subdomains: "0123", maxZoom: 21, maxNativeZoom: 20, keepBuffer: 2 }).addTo(m);
      sat.current.bringToBack();
    }
  }, [basemap, satellite]);

  // the ground: real tiles of whichever side has them
  useEffect(() => {
    const m = map.current;
    if (!m) return;
    ground.current?.remove();
    ground.current = null;
    const sources: { cols: Cols; url: string }[] = [];
    if (b?.imagery && colsB) sources.push({ cols: colsB, url: b.imagery });
    if (a.imagery) sources.push({ cols: colsA, url: a.imagery });
    if (!imagery || !sources.length) return;
    const url = (u: string, x: number, y: number) => u.replace("{z}", String(z)).replace("{x}", String(x)).replace("{y}", String(y));
    const Ground = L.GridLayer.extend({
      createTile(coords: L.Coords, done: L.DoneCallback) {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 256;
        const ctx = canvas.getContext("2d")!;
        const zd = coords.z;
        const jobs: { u: string; dx: number; dy: number; s: number }[] = [];
        if (zd >= z) {
          const s = 2 ** (zd - z);
          const x = Math.floor(coords.x / s);
          const y = Math.floor(coords.y / s);
          const src = sources.find((q) => (q.cols.get(x) ?? []).some((r) => r[0] <= y && y <= r[1]));
          if (src) jobs.push({ u: url(src.url, x, y), dx: -(coords.x % s) * 256, dy: -(coords.y % s) * 256, s: 256 * s });
        } else {
          // close in: every real tile; further out: one real tile per quarter
          const span = 2 ** (z - zd);
          const per = zd >= z - 1 ? span : Math.min(2, span);
          const k = span / per;
          for (let i = 0; i < per; i++)
            for (let j = 0; j < per; j++) {
              const x0 = coords.x * span + i * k;
              const y0 = coords.y * span + j * k;
              for (const src of sources) {
                const t = k === 1 ? ((src.cols.get(x0) ?? []).some((r) => r[0] <= y0 && y0 <= r[1]) ? ([x0, y0] as [number, number]) : null) : nearestTile(src.cols, x0, x0 + k - 1, y0, y0 + k - 1);
                if (t) {
                  jobs.push({ u: url(src.url, t[0], t[1]), dx: (i * 256) / per, dy: (j * 256) / per, s: 256 / per });
                  break;
                }
              }
            }
        }
        if (!jobs.length) {
          setTimeout(() => done(undefined, canvas), 0);
          return canvas;
        }
        let left = jobs.length;
        for (const jb of jobs) {
          const img = new Image();
          img.onload = img.onerror = () => {
            if (img.naturalWidth) ctx.drawImage(img, jb.dx, jb.dy, jb.s, jb.s);
            if (--left === 0) done(undefined, canvas);
          };
          img.src = jb.u;
        }
        return canvas;
      },
    });
    ground.current = new (Ground as unknown as new (o: L.GridLayerOptions) => L.GridLayer)({ maxZoom: 20, keepBuffer: 1, updateWhenZooming: false });
    ground.current.addTo(m).bringToBack();
  }, [a.imagery, b?.imagery, colsA, colsB, imagery, z]);

  // the coverage
  useEffect(() => {
    const m = map.current;
    if (!m) return;
    cover.current?.remove();
    const Cover = L.GridLayer.extend({
      createTile(coords: L.Coords) {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 256;
        const ctx = canvas.getContext("2d")!;
        const g = cellGrid(coords.z, coords.x, coords.y, z, colsA, colsB);
        const cell = 256 / g.c;
        const full = g.k * g.k;
        for (let i = 0; i < g.c; i++)
          for (let j = 0; j < g.c; j++) {
            const n = i * g.c + j;
            const both = g.both[n];
            const onlyA = g.a[n] - both;
            const onlyB = g.b[n] - both;
            const paint = (rgb: readonly number[], frac: number) => {
              if (frac <= 0) return;
              ctx.fillStyle = `rgba(${rgb[0]},${rgb[1]},${rgb[2]},${(0.22 + 0.4 * Math.min(1, frac)).toFixed(3)})`;
              ctx.fillRect(j * cell, i * cell, cell, cell);
            };
            if (colsB) {
              paint(COL.both, both / full);
              paint(COL.a, onlyA / full);
              paint(COL.b, onlyB / full);
            } else {
              paint(COL.both, g.a[n] / full);
            }
          }
        return canvas;
      },
    });
    cover.current = new (Cover as unknown as new (o: L.GridLayerOptions) => L.GridLayer)({ maxZoom: 20, opacity: 1, updateWhenZooming: false });
    cover.current.addTo(m);
  }, [colsA, colsB, z]);

  // DEM outlines and the route
  useEffect(() => {
    const g = overlays.current;
    if (!g) return;
    g.clearLayers();
    for (const d of dems) {
      const [w, s, e, n] = d.bbox;
      L.rectangle(
        [
          [s, w],
          [n, e],
        ],
        { color: d.side === "a" ? "#22d3ee" : "#f59e0b", weight: 1.5, dashArray: "6 5", fill: false },
      )
        .bindTooltip(`${labels.dem}: ${d.name}`)
        .addTo(g);
    }
    // one path for all legs, filled nonzero: the overlaps of the legs do not show darker
    if (corridor?.length) L.polygon(corridor.map((r) => [r]), { color: "#f472b6", weight: 1, opacity: 0.7, fillOpacity: 0.12, fillRule: "nonzero", interactive: false }).addTo(g);
    if (route?.length) L.polyline(route, { color: "#f472b6", weight: 3, opacity: 0.95 }).bindTooltip(labels.route).addTo(g);
  }, [dems, route, corridor, labels.dem, labels.route]);

  // the selected box
  useEffect(() => {
    const m = map.current;
    if (!m) return;
    boxLayer.current?.remove();
    boxLayer.current = null;
    if (box) {
      const [w, s, e, n] = box;
      boxLayer.current = L.rectangle(
        [
          [s, w],
          [n, e],
        ],
        { color: "#ffffff", weight: 2, fillOpacity: 0.06 },
      ).addTo(m);
    }
  }, [box]);

  // drawing a box: press, drag, release
  useEffect(() => {
    const m = map.current;
    if (!m || !selecting) return;
    m.dragging.disable();
    let start: L.LatLng | null = null;
    let rect: L.Rectangle | null = null;
    const down = (e: L.LeafletMouseEvent) => {
      start = e.latlng;
      rect = L.rectangle(L.latLngBounds(start, start), { color: "#ffffff", weight: 2, dashArray: "4 4", fillOpacity: 0.05 }).addTo(m);
    };
    const move = (e: L.LeafletMouseEvent) => {
      if (start && rect) rect.setBounds(L.latLngBounds(start, e.latlng));
    };
    const up = (e: L.LeafletMouseEvent) => {
      if (start) {
        const bb = L.latLngBounds(start, e.latlng);
        rect?.remove();
        if (Math.abs(bb.getEast() - bb.getWest()) > 1e-5) onBox([bb.getWest(), bb.getSouth(), bb.getEast(), bb.getNorth()]);
      }
      start = null;
      rect = null;
      setSelecting(false);
    };
    m.on("mousedown", down).on("mousemove", move).on("mouseup", up);
    return () => {
      m.off("mousedown", down).off("mousemove", move).off("mouseup", up);
      m.dragging.enable();
      rect?.remove();
    };
  }, [selecting, onBox]);

  const btn = (on: boolean) =>
    `flex items-center gap-1.5 rounded-md border px-2 py-1 text-[12px] shadow ${on ? "border-accent bg-accent text-accent-fg" : "border-line bg-card text-fg"}`;
  const chip = (rgb: readonly number[]) => <span className="inline-block size-2.5 rounded-sm" style={{ background: `rgb(${rgb.join(",")})` }} />;
  return (
    <div className="relative h-full min-h-[460px] overflow-hidden rounded-xl border border-line" dir="ltr">
      <div ref={host} className="absolute inset-0 bg-[var(--c-bg)]" style={{ cursor: selecting ? "crosshair" : undefined }} />
      <div className="absolute end-2 top-2 z-[500] flex flex-col items-end gap-1.5">
        <button className={btn(selecting)} onClick={() => setSelecting(!selecting)}>
          <BoxSelect className="size-3.5" />
          {labels.select}
        </button>
        {basemap && (
          <button className={btn(satellite)} onClick={() => setSatellite(!satellite)}>
            <Globe className="size-3.5" />
            {labels.satellite}
          </button>
        )}
        <button className={btn(imagery)} onClick={() => setImagery(!imagery)}>
          <ImageIcon className="size-3.5" />
          {labels.imagery}
        </button>
        <button className={btn(false)} onClick={fit}>
          <Maximize className="size-3.5" />
          {labels.fit}
        </button>
      </div>
      <div className="absolute bottom-2 start-2 z-[500] flex flex-wrap gap-3 rounded-md border border-line bg-card/90 px-2.5 py-1 text-[11.5px] text-muted">
        {b ? (
          <>
            <span className="flex items-center gap-1.5">{chip(COL.both)}{labels.both}</span>
            <span className="flex items-center gap-1.5">{chip(COL.a)}{labels.onlyA}</span>
            <span className="flex items-center gap-1.5">{chip(COL.b)}{labels.b}</span>
          </>
        ) : (
          <span className="flex items-center gap-1.5">{chip(COL.both)}{labels.a}</span>
        )}
        {route && <span className="flex items-center gap-1.5"><span className="inline-block h-0.5 w-4 rounded bg-[#f472b6]" />{labels.route}</span>}
        {corridor?.length && labels.corridor ? <span className="flex items-center gap-1.5"><span className="inline-block size-2.5 rounded-sm border border-[#f472b6] bg-[#f472b6]/20" />{labels.corridor}</span> : null}
      </div>
    </div>
  );
}
