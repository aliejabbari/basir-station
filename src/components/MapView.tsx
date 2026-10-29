import "leaflet/dist/leaflet.css";

import L from "leaflet";
import { Crosshair, Layers } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import type { TrackPoint } from "../lib/types";

/**
 * The flight on a map: MOHAJER's INS track, the points BASIR corrected by a match, and the
 * current position. The satellite layer comes from the board's own z18 tiles (no internet),
 * so it shows from zoom 16; below that the track is drawn on a plain grid.
 */
export function MapView({
  track,
  tileUrl,
  basemap,
  labels,
}: {
  track: TrackPoint[];
  tileUrl: string | null;
  /** Satellite imagery for every zoom (Google, cached), under the board's own tiles. */
  basemap?: string | null;
  labels: { follow: string; satellite: string; ins: string; match: string };
}) {
  const host = useRef<HTMLDivElement>(null);
  const map = useRef<L.Map | null>(null);
  const insLine = useRef<L.Polyline | null>(null);
  const matchLayer = useRef<L.LayerGroup | null>(null);
  const here = useRef<L.CircleMarker | null>(null);
  const tiles = useRef<L.TileLayer | null>(null);
  const drawn = useRef(0);
  const [follow, setFollow] = useState(true);
  const [sat, setSat] = useState(true);

  useEffect(() => {
    if (!host.current || map.current) return;
    const m = L.map(host.current, { zoomControl: true, attributionControl: false, minZoom: 3, maxZoom: 20, zoomSnap: 0.5 });
    m.setView([33.9, 51.55], 13);
    if (basemap) L.tileLayer(basemap, { subdomains: "0123", maxZoom: 21, maxNativeZoom: 20 }).addTo(m).bringToBack();
    insLine.current = L.polyline([], { color: "#22d3ee", weight: 2.5, opacity: 0.9 }).addTo(m);
    matchLayer.current = L.layerGroup().addTo(m);
    here.current = L.circleMarker([0, 0], { radius: 7, color: "#ffffff", weight: 2, fillColor: "#22d3ee", fillOpacity: 1 });
    m.on("dragstart", () => setFollow(false));
    map.current = m;
    return () => {
      m.remove();
      map.current = null;
      drawn.current = 0;
    };
  }, []);

  useEffect(() => {
    const m = map.current;
    if (!m) return;
    if (tiles.current) {
      tiles.current.remove();
      tiles.current = null;
    }
    if (tileUrl && sat) {
      tiles.current = L.tileLayer(tileUrl, { minZoom: 16, maxZoom: 20, minNativeZoom: 18, maxNativeZoom: 18, tileSize: 256, keepBuffer: 1 }).addTo(m);
      tiles.current.bringToBack();
    }
  }, [tileUrl, sat]);

  useEffect(() => {
    const m = map.current;
    if (!m || !insLine.current || !matchLayer.current || !here.current) return;
    if (track.length < drawn.current) {
      insLine.current.setLatLngs([]);
      matchLayer.current.clearLayers();
      drawn.current = 0;
    }
    const fresh = track.slice(drawn.current);
    drawn.current = track.length;
    for (const p of fresh) {
      if (p.kind === 0) insLine.current.addLatLng([p.lat, p.lon]);
      else L.circleMarker([p.lat, p.lon], { radius: 2.5, color: "#34d399", weight: 0, fillOpacity: 0.85 }).addTo(matchLayer.current);
    }
    // keep the map light: the oldest match dots go first
    const layers = matchLayer.current.getLayers();
    if (layers.length > 2500) layers.slice(0, layers.length - 2500).forEach((l) => matchLayer.current?.removeLayer(l));
    const last = [...track].reverse().find((p) => p.kind === 0);
    if (last) {
      here.current.setLatLng([last.lat, last.lon]);
      if (!m.hasLayer(here.current)) {
        here.current.addTo(m);
        m.setView([last.lat, last.lon], 15);
      } else if (follow) {
        m.panTo([last.lat, last.lon], { animate: true, duration: 0.25 });
      }
    }
  }, [track, follow]);

  return (
    <div className="relative h-full min-h-[420px] overflow-hidden rounded-lg border border-line" dir="ltr">
      <div
        ref={host}
        className="absolute inset-0"
        style={{
          background:
            "linear-gradient(var(--c-line) 1px, transparent 1px) 0 0 / 40px 40px, linear-gradient(90deg, var(--c-line) 1px, transparent 1px) 0 0 / 40px 40px, var(--c-bg)",
        }}
      />
      <div className="absolute end-2 top-2 z-[500] flex flex-col gap-1.5">
        <button
          onClick={() => setFollow(!follow)}
          className={`flex items-center gap-1.5 rounded-md border px-2 py-1 text-[12px] shadow ${follow ? "border-accent bg-accent text-accent-fg" : "border-line bg-card text-fg"}`}
        >
          <Crosshair className="size-3.5" />
          {labels.follow}
        </button>
        {tileUrl && (
          <button
            onClick={() => setSat(!sat)}
            className={`flex items-center gap-1.5 rounded-md border px-2 py-1 text-[12px] shadow ${sat ? "border-accent bg-accent text-accent-fg" : "border-line bg-card text-fg"}`}
          >
            <Layers className="size-3.5" />
            {labels.satellite}
          </button>
        )}
      </div>
      <div className="absolute bottom-2 start-2 z-[500] flex gap-3 rounded-md border border-line bg-card/90 px-2.5 py-1 text-[11.5px] text-muted">
        <span className="flex items-center gap-1.5">
          <span className="inline-block h-0.5 w-4 rounded bg-accent" />
          {labels.ins}
        </span>
        <span className="flex items-center gap-1.5">
          <span className="inline-block size-2 rounded-full bg-ok" />
          {labels.match}
        </span>
      </div>
    </div>
  );
}
