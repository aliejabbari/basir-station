import clsx from "clsx";
import type { ReactNode } from "react";

type Tone = "ok" | "warn" | "crit" | "accent" | "info";

const toneVar: Record<Tone, string> = {
  ok: "var(--c-ok)",
  warn: "var(--c-warn)",
  crit: "var(--c-crit)",
  accent: "var(--c-accent)",
  info: "var(--c-info)",
};

/** A tone for a value against warn/crit thresholds (higher is worse). */
export function level(v: number | null | undefined, warn: number, crit: number): Tone {
  if (v == null) return "accent";
  if (v >= crit) return "crit";
  if (v >= warn) return "warn";
  return "ok";
}

/** A compact sparkline of the recent values (left to right in time, whatever the page direction). */
export function Spark({ values, max = 100, tone = "accent", className }: { values: (number | null)[]; max?: number; tone?: Tone; className?: string }) {
  const w = 120;
  const h = 28;
  const pts = values.map((v, i) => [i, v] as const).filter(([, v]) => v != null) as [number, number][];
  if (pts.length < 2) return <svg className={className} width={w} height={h} />;
  const n = Math.max(values.length - 1, 1);
  const top = Math.max(max, ...pts.map(([, v]) => v));
  const xy = pts.map(([i, v]) => [(i / n) * w, h - 2 - (v / top) * (h - 4)] as const);
  const d = xy.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(1)},${y.toFixed(1)}`).join(" ");
  const area = `${d} L${xy[xy.length - 1][0].toFixed(1)},${h} L${xy[0][0].toFixed(1)},${h} Z`;
  return (
    <svg className={clsx("overflow-visible", className)} width={w} height={h} viewBox={`0 0 ${w} ${h}`} style={{ direction: "ltr" }}>
      <path d={area} fill={toneVar[tone]} opacity={0.12} />
      <path d={d} fill="none" stroke={toneVar[tone]} strokeWidth={1.6} strokeLinejoin="round" strokeLinecap="round" />
    </svg>
  );
}

/** A metric tile: ring gauge, the value, a label and a sparkline. */
export function GaugeTile({
  label,
  value,
  display,
  sub,
  tone = "accent",
  history,
  max = 100,
  icon,
}: {
  label: ReactNode;
  value: number | null;
  display: ReactNode;
  sub?: ReactNode;
  tone?: Tone;
  history?: (number | null)[];
  max?: number;
  icon?: ReactNode;
}) {
  const r = 22;
  const c = 2 * Math.PI * r;
  const frac = value == null ? 0 : Math.max(0, Math.min(1, value / max));
  return (
    <div className="flex min-w-0 flex-col gap-2 rounded-xl border border-line bg-card p-3.5">
      <div className="flex items-center justify-between gap-2">
        <span className="flex items-center gap-1.5 text-[12.5px] text-muted">
          {icon}
          {label}
        </span>
        {history && <Spark values={history} tone={tone} max={max} className="opacity-90" />}
      </div>
      <div className="flex items-center gap-3">
        <svg width={56} height={56} viewBox="0 0 56 56" className="shrink-0 -rotate-90">
          <circle cx={28} cy={28} r={r} fill="none" stroke="var(--c-line)" strokeWidth={5} />
          <circle
            cx={28}
            cy={28}
            r={r}
            fill="none"
            stroke={toneVar[tone]}
            strokeWidth={5}
            strokeLinecap="round"
            strokeDasharray={`${c * frac} ${c}`}
            style={{ transition: "stroke-dasharray 0.6s ease" }}
          />
        </svg>
        <div className="min-w-0">
          <div className="text-[21px] font-bold leading-none tabular-nums">{display}</div>
          {sub && <div className="mt-1 truncate text-[12px] text-dim">{sub}</div>}
        </div>
      </div>
    </div>
  );
}
