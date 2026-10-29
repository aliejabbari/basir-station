import clsx from "clsx";
import { Minus, Plus, RotateCcw, X } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../i18n";

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/**
 * Frames from the board without flicker: the next frame is fetched in full and only then replaces the
 * one on screen (an <img> whose src changes goes blank until the new image arrives).
 */
export function useLiveFrames(url: ((n: number) => string) | null, minIntervalMs = 0): { src: string | null; blob: Blob | null } {
  const [frame, setFrame] = useState<{ src: string | null; blob: Blob | null }>({ src: null, blob: null });
  const urlRef = useRef(url);
  urlRef.current = url;
  const active = url != null;
  useEffect(() => {
    if (!active) return;
    let live = true;
    let prev: string | null = null;
    let n = 0;
    void (async () => {
      while (live) {
        const t0 = performance.now();
        const u = urlRef.current;
        if (!u) break;
        try {
          const r = await fetch(u(n++), { cache: "no-store" });
          if (r.ok) {
            const blob = await r.blob();
            const src = URL.createObjectURL(blob);
            // decode before swapping, so the old frame stays until the new one can be painted
            const img = new Image();
            img.src = src;
            await img.decode().catch(() => undefined);
            if (!live) {
              URL.revokeObjectURL(src);
              break;
            }
            setFrame({ src, blob });
            if (prev) setTimeout((p: string) => URL.revokeObjectURL(p), 500, prev);
            prev = src;
          } else {
            await sleep(400);
          }
        } catch {
          await sleep(600);
        }
        const left = minIntervalMs - (performance.now() - t0);
        if (left > 0) await sleep(left);
      }
    })();
    return () => {
      live = false;
      if (prev) setTimeout((p: string) => URL.revokeObjectURL(p), 500, prev);
    };
  }, [active, minIntervalMs]);
  return frame;
}

/** Sharpness of a grey image: gradient energy over brightness squared (the board's focus measure). */
async function sharpness(blob: Blob): Promise<number | null> {
  try {
    const bmp = await createImageBitmap(blob);
    const w = bmp.width;
    const h = bmp.height;
    const c = document.createElement("canvas");
    c.width = w;
    c.height = h;
    const g = c.getContext("2d", { willReadFrequently: true });
    if (!g) return null;
    g.drawImage(bmp, 0, 0);
    const d = g.getImageData(0, 0, w, h).data;
    let sum = 0;
    let energy = 0;
    let n = 0;
    for (let y = 1; y < h - 1; y++) {
      for (let x = 1; x < w - 1; x++) {
        const i = (y * w + x) * 4;
        const gx = d[i + 4] - d[i - 4];
        const gy = d[i + w * 4] - d[i - w * 4];
        energy += gx * gx + gy * gy;
        sum += d[i];
        n++;
      }
    }
    const mean = sum / Math.max(1, n);
    return (1000 * energy) / Math.max(1, n) / Math.max(1, mean * mean);
  } catch {
    return null;
  }
}

const VIEW = 376;
const ZOOMS = [1, 2, 4] as const;

/** Side of the sensor window the loupe shows at a zoom. */
export const loupeSize = (zoom: number) => Math.round(VIEW / zoom);

/** Keeps the loupe window inside the sensor (the board clamps the same way). */
export function clampCenter(c: { x: number; y: number }, size: number, W: number, H: number) {
  const h = size / 2;
  return { x: Math.round(Math.min(Math.max(c.x, h), W - h)), y: Math.round(Math.min(Math.max(c.y, h), H - h)) };
}

/**
 * A live loupe at full sensor resolution: 1:1, 2:1 or 4:1 around a chosen point, with the sharpness
 * of exactly that window and its best value so far. Drag to move it, the wheel or buttons to zoom.
 */
export function Loupe({
  center,
  setCenter,
  zoom,
  setZoom,
  W,
  H,
  url,
  onClose,
}: {
  center: { x: number; y: number };
  setCenter: (c: { x: number; y: number }) => void;
  zoom: (typeof ZOOMS)[number];
  setZoom: (z: (typeof ZOOMS)[number]) => void;
  W: number;
  H: number;
  url: (path: string) => string;
  onClose: () => void;
}) {
  const { t, f, fill } = useI18n();
  const size = loupeSize(zoom);
  const centerRef = useRef(center);
  centerRef.current = center;
  const frame = useLiveFrames((n) => url(`/crop.jpg?x=${centerRef.current.x}&y=${centerRef.current.y}&size=${size}&q=95&n=${n}`), 120);
  const [score, setScore] = useState<number | null>(null);
  const [peak, setPeak] = useState(0);
  const drag = useRef<{ x: number; y: number; cx: number; cy: number } | null>(null);

  useEffect(() => {
    if (!frame.blob) return;
    let live = true;
    void sharpness(frame.blob).then((v) => {
      if (!live || v == null) return;
      setScore(v);
      setPeak((p) => Math.max(p, v));
    });
    return () => {
      live = false;
    };
  }, [frame.blob]);
  // a new place or zoom is a new measurement
  useEffect(() => setPeak(0), [center.x, center.y, zoom]);

  const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
  const pct = peak > 0 && score != null ? Math.min(100, (100 * score) / peak) : 0;
  const zoomBtn = (z: (typeof ZOOMS)[number], label: ReactNode) => (
    <button
      key={z}
      onClick={() => setZoom(z)}
      className={clsx("rounded-md border px-2 py-0.5 text-[12px]", zoom === z ? "border-accent bg-accent text-accent-fg" : "border-line bg-card text-fg")}
    >
      {label}
    </button>
  );
  return (
    <div className="rounded-xl border border-line bg-card p-3">
      <div className="mb-2 flex flex-wrap items-center justify-between gap-2" dir="ltr">
        <div className="flex items-center gap-1.5">
          {ZOOMS.map((z) => zoomBtn(z, `${z}:1`))}
          <button className="rounded-md border border-line px-1.5 py-0.5" title={t.camera.zoomOut} onClick={() => setZoom(ZOOMS[Math.max(0, ZOOMS.indexOf(zoom) - 1)])}>
            <Minus className="size-3.5" />
          </button>
          <button className="rounded-md border border-line px-1.5 py-0.5" title={t.camera.zoomIn} onClick={() => setZoom(ZOOMS[Math.min(ZOOMS.length - 1, ZOOMS.indexOf(zoom) + 1)])}>
            <Plus className="size-3.5" />
          </button>
        </div>
        <button className="text-dim hover:text-fg" onClick={onClose} title={t.common.close}>
          <X className="size-4" />
        </button>
      </div>
      <div
        className="relative mx-auto cursor-grab overflow-hidden rounded-lg bg-black active:cursor-grabbing"
        style={{ width: VIEW, maxWidth: "100%", aspectRatio: "1 / 1", touchAction: "none" }}
        onPointerDown={(e) => {
          (e.target as HTMLElement).setPointerCapture(e.pointerId);
          drag.current = { x: e.clientX, y: e.clientY, cx: center.x, cy: center.y };
        }}
        onPointerMove={(e) => {
          const d = drag.current;
          if (!d) return;
          const k = size / (e.currentTarget as HTMLElement).getBoundingClientRect().width;
          setCenter(clampCenter({ x: d.cx - (e.clientX - d.x) * k, y: d.cy - (e.clientY - d.y) * k }, size, W, H));
        }}
        onPointerUp={() => (drag.current = null)}
        onWheel={(e) => {
          const i = ZOOMS.indexOf(zoom) + (e.deltaY < 0 ? 1 : -1);
          setZoom(ZOOMS[clamp(i, 0, ZOOMS.length - 1)]);
        }}
      >
        {frame.src && (
          <img src={frame.src} alt="" draggable={false} className="block size-full select-none" style={{ imageRendering: zoom > 1 ? "pixelated" : "auto" }} />
        )}
        <div className="pointer-events-none absolute left-1/2 top-1/2 size-5 -translate-x-1/2 -translate-y-1/2 border border-white/60" />
      </div>
      <div className="mt-2 space-y-1">
        <div className="flex justify-between text-[12.5px]">
          <span>{fill(t.camera.loupeAt, { x: center.x, y: center.y, z: zoom })}</span>
          <span className={clsx(pct >= 97 ? "text-ok" : pct >= 85 ? "text-warn" : "text-muted")}>
            {score != null ? `${f.num(score, 1)} · ${f.pct(pct, 0)}` : "…"}
          </span>
        </div>
        <div className="h-2 overflow-hidden rounded-full bg-raised">
          <div className={clsx("h-full rounded-full transition-all", pct >= 97 ? "bg-ok" : pct >= 85 ? "bg-warn" : "bg-accent")} style={{ width: `${pct}%` }} />
        </div>
        <div className="flex items-center justify-between text-[11.5px] text-dim">
          <span>{t.camera.loupeHint}</span>
          <button className="flex items-center gap-1 hover:text-fg" onClick={() => setPeak(0)}>
            <RotateCcw className="size-3" />
            {t.camera.resetPeaks}
          </button>
        </div>
      </div>
    </div>
  );
}

export type LoupeZoom = (typeof ZOOMS)[number];
