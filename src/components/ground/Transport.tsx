import clsx from "clsx";
import { Pause, Play } from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";

import type { ReplayView } from "../../lib/types";

export const SPEEDS = [1, 2, 4, 8, 16];

function clock(s: number): string {
  if (!Number.isFinite(s) || s < 0) s = 0;
  const x = Math.round(s);
  const h = Math.floor(x / 3600);
  const m = Math.floor((x % 3600) / 60);
  const sec = x % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return h ? `${h}:${two(m)}:${two(sec)}` : `${m}:${two(sec)}`;
}

const MARK: Record<number, string> = { 1: "#fbbf24", 3: "#a78bfa", 0: "rgba(154,171,189,0.35)" };

/** Play, pause, speed and a timeline of the run (where the matcher and the classical stage had fixes). */
export const Transport = memo(function Transport({
  replay,
  marks,
  onPlay,
  onSpeed,
  onSeek,
  labels,
}: {
  replay: ReplayView;
  marks: [number, number][];
  onPlay: (play: boolean) => void;
  onSpeed: (x: number) => void;
  onSeek: (t: number) => void;
  labels: { play: string; pause: string; speed: string; seek: string };
}) {
  const bar = useRef<HTMLDivElement>(null);
  const [drag, setDrag] = useState<number | null>(null);
  const lastSeek = useRef(0);
  const span = Math.max(1e-6, replay.t1 - replay.t0);
  const t = drag ?? replay.t;
  const frac = Math.min(1, Math.max(0, (t - replay.t0) / span));
  const at = (clientX: number) => {
    const el = bar.current;
    if (!el) return replay.t;
    const r = el.getBoundingClientRect();
    const rtl = getComputedStyle(el).direction === "rtl";
    let k = (clientX - r.left) / Math.max(1, r.width);
    if (rtl) k = 1 - k;
    return replay.t0 + Math.min(1, Math.max(0, k)) * span;
  };
  useEffect(() => {
    if (drag == null) return;
    const move = (e: PointerEvent) => {
      const v = at(e.clientX);
      setDrag(v);
      const now = performance.now();
      if (now - lastSeek.current > 150) {
        lastSeek.current = now;
        onSeek(v);
      }
    };
    const up = (e: PointerEvent) => {
      onSeek(at(e.clientX));
      setDrag(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up, { once: true });
    return () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [drag != null]);
  return (
    <div className="pointer-events-auto flex h-11 w-[min(640px,calc(100vw-420px))] min-w-[380px] items-center gap-3 rounded-xl border border-white/[0.09] bg-[#0a1017]/[0.86] px-3 shadow-[0_8px_30px_rgba(0,0,0,0.35)] backdrop-blur-md" data-transport>
      <button
        className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-accent text-accent-fg hover:brightness-110"
        onClick={() => onPlay(!replay.playing)}
        title={replay.playing ? labels.pause : labels.play}
        aria-label={replay.playing ? labels.pause : labels.play}
        data-play
      >
        {replay.playing ? <Pause className="size-4" /> : <Play className="size-4" />}
      </button>
      <span className="w-[5.5ch] shrink-0 text-end font-mono text-[12px] tabular-nums text-fg" dir="ltr" data-elapsed>
        {clock(t - replay.t0)}
      </span>
      <div
        ref={bar}
        className="relative h-7 min-w-0 flex-1 cursor-pointer touch-none"
        role="slider"
        aria-label={labels.seek}
        aria-valuemin={0}
        aria-valuemax={Math.round(span)}
        aria-valuenow={Math.round(t - replay.t0)}
        tabIndex={0}
        onPointerDown={(e) => {
          const v = at(e.clientX);
          setDrag(v);
          lastSeek.current = performance.now();
          onSeek(v);
        }}
        onKeyDown={(e) => {
          const step = e.shiftKey ? 30 : 5;
          if (e.key === "ArrowRight" || e.key === "ArrowLeft") {
            e.preventDefault();
            const rtl = getComputedStyle(e.currentTarget).direction === "rtl";
            const fwd = (e.key === "ArrowRight") !== rtl;
            onSeek(Math.min(replay.t1, Math.max(replay.t0, replay.t + (fwd ? step : -step))));
          }
        }}
      >
        <div className="absolute inset-x-0 top-1/2 h-[6px] -translate-y-1/2 overflow-hidden rounded-full bg-white/[0.08]">
          <svg className="absolute inset-0 h-full w-full" preserveAspectRatio="none" viewBox="0 0 1000 1" aria-hidden>
            {marks.map(([mt, k], i) => {
              const x = ((mt - replay.t0) / span) * 1000;
              return <rect key={i} x={x - 1.4} y={0} width={2.8} height={1} fill={MARK[k] ?? MARK[0]} />;
            })}
          </svg>
        </div>
        <div className="absolute top-1/2 h-[6px] -translate-y-1/2 rounded-full bg-white/[0.18]" style={{ insetInlineStart: 0, width: `${frac * 100}%` }} />
        <div className="absolute top-1/2 size-3.5 -translate-y-1/2 rounded-full border-2 border-[#0a1017] bg-white shadow" style={{ insetInlineStart: `calc(${frac * 100}% - 7px)` }} data-thumb />
      </div>
      <span className="w-[5.5ch] shrink-0 font-mono text-[12px] tabular-nums text-dim" dir="ltr">
        {clock(span)}
      </span>
      <div className="flex shrink-0 items-center gap-0.5 rounded-lg bg-white/[0.06] p-0.5" role="group" aria-label={labels.speed}>
        {SPEEDS.map((x) => (
          <button
            key={x}
            onClick={() => onSpeed(x)}
            className={clsx("h-6 min-w-[2.6ch] rounded-md px-1.5 font-mono text-[11.5px] tabular-nums", Math.abs(replay.speed - x) < 1e-6 ? "bg-white/[0.16] text-fg" : "text-dim hover:text-muted")}
            aria-pressed={Math.abs(replay.speed - x) < 1e-6}
            dir="ltr"
          >
            {x}×
          </button>
        ))}
      </div>
    </div>
  );
});
