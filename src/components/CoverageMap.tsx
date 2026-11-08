import "leaflet/dist/leaflet.css";

import L from "leaflet";
import { BoxSelect, Globe, Image as ImageIcon, Maximize, Pentagon, Route, SquareDashed, Trash2 } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { cellGrid, colsOf, nearestTile, type Cols } from "../lib/maps";
import { zoneRings } from "../lib/region";
import type { AreaShape, LatLon, ZoomIndex } from "../lib/types";

/** What a click on the map does: nothing (pan, select), or draw a shape. */
export type DrawTool = "none" | "polygon" | "route" | "rect" | "hole";

export interface DrawLabels {
  polygon: string;
  route: string;
  rect: string;
  hole: string;
  remove: string;
  hint: Record<Exclude<DrawTool, "none">, string>;
  editHint: string;
  holes: string;
  area: string;
}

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
  shapes,
  selected,
  onSelect,
  onShapes,
  tool,
  onTool,
  newShape,
  holes,
  fitTo,
  labels,
  draw,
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
  /** The area selection, drawn and editable (null: no drawing on this map). */
  shapes: AreaShape[] | null;
  selected: string | null;
  onSelect: (id: string | null) => void;
  onShapes: (next: AreaShape[]) => void;
  tool: DrawTool;
  onTool: (t: DrawTool) => void;
  /** A new shape of this kind from these points (the page names it and picks its widths). */
  newShape: (kind: "polygon" | "route" | "rect", pts: LatLon[]) => AreaShape;
  /** Tiles of the area at zoom z that no copy has, drawn red. */
  holes: Cols | null;
  /** Show this box (west, south, east, north) whenever `key` changes. */
  fitTo: { bbox: [number, number, number, number]; key: number } | null;
  labels: { both: string; a: string; b: string; onlyA: string; imagery: string; satellite: string; select: string; fit: string; dem: string; route: string; corridor?: string };
  draw: DrawLabels;
}) {
  const host = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const cover = useRef<L.GridLayer | null>(null);
  const ground = useRef<L.GridLayer | null>(null);
  const overlays = useRef<L.LayerGroup | null>(null);
  const shapeLayer = useRef<L.LayerGroup | null>(null);
  const handleLayer = useRef<L.LayerGroup | null>(null);
  const holeLayer = useRef<L.GridLayer | null>(null);
  const [imagery, setImagery] = useState(!basemap);
  const [satellite, setSatellite] = useState(true);
  const sat = useRef<L.TileLayer | null>(null);
  const colsA = useMemo(() => colsOf(a.zi), [a.zi]);
  const colsB = useMemo(() => (b ? colsOf(b.zi) : null), [b]);

  useEffect(() => {
    if (!host.current || map.current) return;
    const m = L.map(host.current, { zoomControl: true, attributionControl: false, minZoom: 3, maxZoom: 20, zoomSnap: 0.5, preferCanvas: true });
    m.setView([32.6, 51.7], 9);
    overlays.current = L.layerGroup().addTo(m);
    shapeLayer.current = L.layerGroup().addTo(m);
    handleLayer.current = L.layerGroup().addTo(m);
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

  // the holes: tiles of the area nobody has, red
  useEffect(() => {
    const m = map.current;
    if (!m) return;
    holeLayer.current?.remove();
    holeLayer.current = null;
    if (!holes?.size) return;
    const Holes = L.GridLayer.extend({
      createTile(coords: L.Coords) {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 256;
        const ctx = canvas.getContext("2d")!;
        const g = cellGrid(coords.z, coords.x, coords.y, z, holes, null);
        const cell = 256 / g.c;
        const full = g.k * g.k;
        for (let i = 0; i < g.c; i++)
          for (let j = 0; j < g.c; j++) {
            const f = g.a[i * g.c + j] / full;
            if (f <= 0) continue;
            ctx.fillStyle = `rgba(239,68,68,${(0.35 + 0.45 * Math.min(1, f)).toFixed(3)})`;
            ctx.fillRect(j * cell, i * cell, cell, cell);
          }
        return canvas;
      },
    });
    holeLayer.current = new (Holes as unknown as new (o: L.GridLayerOptions) => L.GridLayer)({ maxZoom: 20, updateWhenZooming: false, zIndex: 5 });
    holeLayer.current.addTo(m);
  }, [holes, z]);

  // a box to show (an imported or chosen area)
  useEffect(() => {
    const m = map.current;
    if (!m || !fitTo) return;
    const [w, s, e, n] = fitTo.bbox;
    m.fitBounds(
      [
        [s, w],
        [n, e],
      ],
      { padding: [30, 30], maxZoom: 17 },
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fitTo?.key]);

  // the area's shapes; the selected one with its handles
  const live = useRef<{ shapes: AreaShape[] }>({ shapes: shapes ?? [] });
  live.current.shapes = shapes ?? [];
  useEffect(() => {
    const g = shapeLayer.current;
    const hg = handleLayer.current;
    const m = map.current;
    if (!g || !hg || !m) return;
    g.clearLayers();
    hg.clearLayers();
    if (!shapes) return;
    const interactive = tool === "none";
    const geom: Record<string, L.Polyline<GeoJSON.Geometry>> = {};
    for (const sh of shapes) {
      const on = sh.id === selected;
      const color = on ? "#fde047" : "#ffffff";
      const zone = zoneRings(sh);
      if (zone.length) L.polygon(zone.map((r) => [r]), { color, weight: 1, opacity: 0.55, dashArray: "4 4", fillOpacity: on ? 0.1 : 0.06, fillRule: "nonzero", interactive: false }).addTo(g);
      let layer: L.Polyline<GeoJSON.Geometry>;
      if (sh.kind === "polygon") layer = L.polygon(sh.rings, { color, weight: on ? 3 : 2, fillOpacity: on ? 0.12 : 0.07, fillRule: "evenodd", interactive });
      else if (sh.kind === "rect") {
        const [w, s, e, n] = sh.bbox;
        layer = L.polygon([[s, w], [s, e], [n, e], [n, w]], { color, weight: on ? 3 : 2, fillOpacity: on ? 0.12 : 0.07, interactive });
      } else layer = L.polyline(sh.points, { color, weight: on ? 4 : 3, opacity: 0.95, interactive });
      layer.bindTooltip(sh.name, { sticky: true });
      layer.on("click", (e: L.LeafletMouseEvent) => {
        L.DomEvent.stopPropagation(e);
        onSelect(sh.id);
      });
      layer.addTo(g);
      geom[sh.id] = layer;
    }
    const sel = shapes.find((x) => x.id === selected);
    if (!sel || tool !== "none") return;
    // handles: corners to drag, midpoints to add a corner, right-click a corner to remove it
    const dot = (main: boolean) =>
      L.divIcon({
        className: "",
        iconSize: main ? [14, 14] : [10, 10],
        html: `<div style="width:100%;height:100%;border-radius:50%;background:${main ? "#fde047" : "rgba(253,224,71,.45)"};border:2px solid #111827;box-shadow:0 0 0 1px #fde047;cursor:${main ? "move" : "copy"}"></div>`,
      });
    const commit = (next: AreaShape) => onShapes(live.current.shapes.map((x) => (x.id === next.id ? next : x)));
    const rings: LatLon[][] = sel.kind === "polygon" ? sel.rings : sel.kind === "corridor" ? [sel.points] : [];
    const closed = sel.kind === "polygon";
    if (sel.kind === "rect") {
      const [w, s, e, n] = sel.bbox;
      const corners: LatLon[] = [
        [s, w],
        [s, e],
        [n, e],
        [n, w],
      ];
      corners.forEach((c, i) => {
        const mk = L.marker(c, { icon: dot(true), draggable: true, keyboard: false }).addTo(hg);
        const opposite = corners[(i + 2) % 4];
        const box = (ll: L.LatLng): [number, number, number, number] => [Math.min(ll.lng, opposite[1]), Math.min(ll.lat, opposite[0]), Math.max(ll.lng, opposite[1]), Math.max(ll.lat, opposite[0])];
        mk.on("drag", (ev) => {
          const [w2, s2, e2, n2] = box((ev as L.LeafletMouseEvent).latlng);
          (geom[sel.id] as L.Polygon).setLatLngs([[s2, w2], [s2, e2], [n2, e2], [n2, w2]]);
        });
        mk.on("dragend", () => commit({ ...sel, bbox: box(mk.getLatLng()) }));
      });
      return;
    }
    rings.forEach((ring, ri) => {
      const pts = ring.slice();
      const minPts = closed ? 3 : 2;
      const setRing = (r: LatLon[]): AreaShape =>
        sel.kind === "polygon" ? { ...sel, rings: sel.rings.map((x, k) => (k === ri ? r : x)) } : sel.kind === "corridor" ? { ...sel, points: r } : sel;
      const redraw = (r: LatLon[]) => {
        const l = geom[sel.id];
        if (sel.kind === "polygon") (l as L.Polygon).setLatLngs(sel.rings.map((x, k) => (k === ri ? r : x)));
        else l.setLatLngs(r);
      };
      pts.forEach((p, i) => {
        const mk = L.marker(p, { icon: dot(true), draggable: true, keyboard: false }).addTo(hg);
        mk.on("drag", (ev) => {
          const ll = (ev as L.LeafletMouseEvent).latlng;
          const r = pts.slice();
          r[i] = [ll.lat, ll.lng];
          redraw(r);
        });
        mk.on("dragend", () => {
          const ll = mk.getLatLng();
          const r = pts.slice();
          r[i] = [ll.lat, ll.lng];
          commit(setRing(r));
        });
        mk.on("contextmenu", (ev) => {
          L.DomEvent.stopPropagation(ev);
          if (pts.length <= minPts) return;
          commit(setRing(pts.filter((_, k) => k !== i)));
        });
      });
      const n = closed ? pts.length : pts.length - 1;
      for (let i = 0; i < n; i++) {
        const a = pts[i];
        const b = pts[(i + 1) % pts.length];
        const mid: LatLon = [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2];
        const mk = L.marker(mid, { icon: dot(false), draggable: true, keyboard: false }).addTo(hg);
        const withNew = (ll: L.LatLng) => [...pts.slice(0, i + 1), [ll.lat, ll.lng] as LatLon, ...pts.slice(i + 1)];
        mk.on("drag", (ev) => redraw(withNew((ev as L.LeafletMouseEvent).latlng)));
        mk.on("dragend", () => commit(setRing(withNew(mk.getLatLng()))));
        mk.on("click", (ev) => {
          L.DomEvent.stopPropagation(ev);
          commit(setRing(withNew(mk.getLatLng())));
        });
      }
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shapes, selected, tool]);

  // a click on empty ground lets go of the selected shape
  useEffect(() => {
    const m = map.current;
    if (!m || tool !== "none") return;
    const click = () => onSelect(null);
    m.on("click", click);
    return () => {
      m.off("click", click);
    };
  }, [tool, onSelect]);

  // the selected shape goes with Delete
  useEffect(() => {
    if (tool !== "none" || !selected) return;
    const key = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT" || t.isContentEditable)) return;
      if (e.key === "Delete") {
        onShapes(live.current.shapes.filter((x) => x.id !== selected));
        onSelect(null);
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [tool, selected, onShapes, onSelect]);

  // drawing a polygon, a hole or a route: click by click; double-click or Enter ends it,
  // Backspace takes the last corner back, Escape gives up
  useEffect(() => {
    const m = map.current;
    if (!m || (tool !== "polygon" && tool !== "route" && tool !== "hole")) return;
    m.doubleClickZoom.disable();
    const pts: LatLon[] = [];
    const g = L.layerGroup().addTo(m);
    let cursor: L.LatLng | null = null;
    const closed = tool !== "route";
    const paint = () => {
      g.clearLayers();
      const line: LatLon[] = cursor ? [...pts, [cursor.lat, cursor.lng]] : pts.slice();
      if (closed && line.length >= 3) L.polygon(line, { color: "#fde047", weight: 2, dashArray: "5 5", fillOpacity: 0.08, interactive: false }).addTo(g);
      else if (line.length >= 2) L.polyline(line, { color: "#fde047", weight: 3, dashArray: "5 5", interactive: false }).addTo(g);
      pts.forEach((p, i) => L.circleMarker(p, { radius: i === 0 ? 6 : 4, color: "#111827", weight: 2, fillColor: "#fde047", fillOpacity: 1, interactive: false }).addTo(g));
    };
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      const need = closed ? 3 : 2;
      if (pts.length >= need) {
        if (tool === "hole") {
          const sel = live.current.shapes.find((x) => x.id === selected && x.kind === "polygon");
          if (sel && sel.kind === "polygon") onShapes(live.current.shapes.map((x) => (x.id === sel.id ? { ...sel, rings: [...sel.rings, pts.slice()] } : x)));
        } else {
          const sh = newShape(tool === "polygon" ? "polygon" : "route", pts.slice());
          onShapes([...live.current.shapes, sh]);
          onSelect(sh.id);
        }
      }
      onTool("none");
    };
    const click = (e: L.LeafletMouseEvent) => {
      // the second click of a double-click ends the shape (also where no dblclick event comes)
      if ((e.originalEvent as MouseEvent | undefined)?.detail === 2 && pts.length) return finish();
      const last = pts[pts.length - 1];
      // the second click of a double-click is no new corner
      if (last && m.latLngToContainerPoint(L.latLng(last[0], last[1])).distanceTo(e.containerPoint) < 4) return;
      // a click on the first corner closes the outline
      if (closed && pts.length >= 3 && m.latLngToContainerPoint(L.latLng(pts[0][0], pts[0][1])).distanceTo(e.containerPoint) < 8) return finish();
      pts.push([e.latlng.lat, e.latlng.lng]);
      paint();
    };
    const move = (e: L.LeafletMouseEvent) => {
      cursor = e.latlng;
      paint();
    };
    const dbl = (e: L.LeafletMouseEvent) => {
      L.DomEvent.stop(e.originalEvent);
      finish();
    };
    const key = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.tagName === "SELECT")) return;
      if (e.key === "Enter") finish();
      else if (e.key === "Escape") onTool("none");
      else if (e.key === "Backspace" || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z")) {
        e.preventDefault();
        pts.pop();
        paint();
      }
    };
    m.on("click", click).on("mousemove", move).on("dblclick", dbl);
    window.addEventListener("keydown", key);
    return () => {
      m.off("click", click).off("mousemove", move).off("dblclick", dbl);
      window.removeEventListener("keydown", key);
      g.remove();
      m.doubleClickZoom.enable();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tool]);

  // drawing a rectangle: press, drag, release
  useEffect(() => {
    const m = map.current;
    if (!m || tool !== "rect") return;
    m.dragging.disable();
    let start: L.LatLng | null = null;
    let rect: L.Rectangle | null = null;
    const down = (e: L.LeafletMouseEvent) => {
      start = e.latlng;
      rect = L.rectangle(L.latLngBounds(start, start), { color: "#fde047", weight: 2, dashArray: "4 4", fillOpacity: 0.05 }).addTo(m);
    };
    const move = (e: L.LeafletMouseEvent) => {
      if (start && rect) rect.setBounds(L.latLngBounds(start, e.latlng));
    };
    const up = (e: L.LeafletMouseEvent) => {
      if (start) {
        const bb = L.latLngBounds(start, e.latlng);
        rect?.remove();
        if (Math.abs(bb.getEast() - bb.getWest()) > 1e-5 && Math.abs(bb.getNorth() - bb.getSouth()) > 1e-5) {
          const sh = newShape("rect", [
            [bb.getSouth(), bb.getWest()],
            [bb.getNorth(), bb.getEast()],
          ]);
          onShapes([...live.current.shapes, sh]);
          onSelect(sh.id);
        }
      }
      start = null;
      rect = null;
      onTool("none");
    };
    const key = (e: KeyboardEvent) => e.key === "Escape" && onTool("none");
    m.on("mousedown", down).on("mousemove", move).on("mouseup", up);
    window.addEventListener("keydown", key);
    return () => {
      m.off("mousedown", down).off("mousemove", move).off("mouseup", up);
      window.removeEventListener("keydown", key);
      m.dragging.enable();
      rect?.remove();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tool]);

  const btn = (on: boolean) =>
    `flex items-center gap-1.5 rounded-md border px-2 py-1 text-[12px] shadow ${on ? "border-accent bg-accent text-accent-fg" : "border-line bg-card text-fg"}`;
  const selectedPolygon = !!shapes?.some((x) => x.id === selected && x.kind === "polygon");
  const chip = (rgb: readonly number[]) => <span className="inline-block size-2.5 rounded-sm" style={{ background: `rgb(${rgb.join(",")})` }} />;
  return (
    <div className="relative h-full min-h-[460px] overflow-hidden rounded-xl border border-line" dir="ltr">
      <div ref={host} className="absolute inset-0 bg-[var(--c-bg)]" style={{ cursor: tool !== "none" ? "crosshair" : undefined }} />
      <div className="absolute end-2 top-2 z-[500] flex flex-col items-end gap-1.5">
        {shapes && (
          <>
            <button className={btn(tool === "polygon")} onClick={() => onTool(tool === "polygon" ? "none" : "polygon")}>
              <Pentagon className="size-3.5" />
              {draw.polygon}
            </button>
            <button className={btn(tool === "route")} onClick={() => onTool(tool === "route" ? "none" : "route")}>
              <Route className="size-3.5" />
              {draw.route}
            </button>
            <button className={btn(tool === "rect")} onClick={() => onTool(tool === "rect" ? "none" : "rect")}>
              <BoxSelect className="size-3.5" />
              {draw.rect}
            </button>
            {selectedPolygon && (
              <button className={btn(tool === "hole")} onClick={() => onTool(tool === "hole" ? "none" : "hole")}>
                <SquareDashed className="size-3.5" />
                {draw.hole}
              </button>
            )}
            {selected && tool === "none" && (
              <button
                className={btn(false)}
                onClick={() => {
                  onShapes((shapes ?? []).filter((x) => x.id !== selected));
                  onSelect(null);
                }}
              >
                <Trash2 className="size-3.5" />
                {draw.remove}
              </button>
            )}
          </>
        )}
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
      {shapes && (tool !== "none" || selected) && (
        <div className="pointer-events-none absolute start-1/2 top-2 z-[500] max-w-[60%] -translate-x-1/2 rounded-md border border-line bg-card/95 px-2.5 py-1 text-center text-[11.5px] text-fg shadow" dir="auto">
          {tool !== "none" ? draw.hint[tool] : draw.editHint}
        </div>
      )}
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
        {shapes?.length ? <span className="flex items-center gap-1.5"><span className="inline-block size-2.5 rounded-sm border border-white bg-white/20" />{draw.area}</span> : null}
        {holes?.size ? <span className="flex items-center gap-1.5"><span className="inline-block size-2.5 rounded-sm bg-[#ef4444]" />{draw.holes}</span> : null}
      </div>
    </div>
  );
}
