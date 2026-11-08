import clsx from "clsx";
import { ChevronDown, Info } from "lucide-react";
import { memo, useState, type ReactNode } from "react";

import type { I18n } from "../../i18n";
import { STALE } from "../../lib/ground";
import type { BasirState, GroundView, LiveView } from "../../lib/types";

type Tone = "ok" | "warn" | "crit" | "info" | "neutral";

export const STATE_TONE: Record<BasirState, Tone> = {
  no_feed: "crit",
  stopped: "crit",
  starting: "neutral",
  waiting_autopilot: "warn",
  no_camera: "crit",
  no_frames: "warn",
  tracking: "ok",
  searching: "info",
  confirming: "info",
  lost: "warn",
  no_fix: "warn",
};

const TONE_TEXT: Record<Tone, string> = { ok: "text-ok", warn: "text-warn", crit: "text-crit", info: "text-info", neutral: "text-fg" };
const TONE_DOT: Record<Tone, string> = { ok: "bg-ok", warn: "bg-warn", crit: "bg-crit", info: "bg-info", neutral: "bg-dim" };

/** Latin digits, a fixed number of decimals (tabular in the mono face). */
export function fx(v: number | null | undefined, digits = 0): string {
  if (v == null || !Number.isFinite(v)) return "—";
  return v.toFixed(digits);
}

/** An age in seconds, short: 0.4 s, 12 s, 3 min, 2 h. */
export function ageText(s: number | null | undefined): string {
  if (s == null || !Number.isFinite(s)) return "—";
  if (s < 9.95) return `${s.toFixed(1)} s`;
  if (s < 100) return `${Math.round(s)} s`;
  if (s < 3600) return `${Math.round(s / 60)} min`;
  return `${Math.round(s / 3600)} h`;
}

function Row({ label, value, unit, stale, title, hl }: { label: ReactNode; value: string; unit?: string; stale?: boolean; title?: string; hl?: Tone }) {
  return (
    <div className="flex h-[22px] items-center justify-between gap-3" title={title}>
      <span className="min-w-0 truncate text-[12px] text-muted">{label}</span>
      <span className={clsx("flex shrink-0 items-baseline font-mono text-[13px] tabular-nums", stale ? "text-dim" : hl ? TONE_TEXT[hl] : "text-fg")} dir="ltr" data-value>
        <span className="inline-block min-w-[6.5ch] text-end">{value}</span>
        <span className="ms-1 inline-block w-[3.4ch] text-start text-[11px] text-dim">{value === "—" ? "" : unit ?? ""}</span>
      </span>
    </div>
  );
}

function Pair({ a, b }: { a: ReactNode; b: ReactNode }) {
  return <div className="grid grid-cols-2 gap-x-4">{a}{b}</div>;
}

function Mini({ label, value, unit, stale, hl, title }: { label: string; value: string; unit?: string; stale?: boolean; hl?: Tone; title?: string }) {
  return (
    <div className="flex h-[22px] items-center justify-between gap-2" title={title}>
      <span className="whitespace-nowrap text-[12px] text-muted">{label}</span>
      <span className={clsx("flex items-baseline font-mono text-[13px] tabular-nums", stale ? "text-dim" : hl ? TONE_TEXT[hl] : "text-fg")} dir="ltr" data-value>
        <span className="inline-block min-w-[4.5ch] text-end">{value}</span>
        {unit !== undefined && <span className="ms-1 inline-block w-[2.4ch] text-start text-[11px] text-dim">{value === "—" ? "" : unit}</span>}
      </span>
    </div>
  );
}

const Sep = () => <div className="my-1.5 h-px bg-white/[0.07]" />;

/**
 * The ground station's instruments: BASIR's state, the autopilot link, height, heading, speed, the
 * last fix sent and how far it is from BASIR's input. Fixed widths and tabular digits, so nothing moves
 * as the numbers change; a value that is old turns grey and says how old.
 */
export const Hud = memo(function Hud({ live, viewAge, i18n, replay }: { live: LiveView | null; viewAge: number; i18n: I18n; replay: boolean }) {
  const { t, fill } = i18n;
  const T = t.live;
  const [open, setOpen] = useState(false);
  const g: GroundView | null = live?.ground ?? null;
  const viewStale = !replay && viewAge > STALE.view;
  const state = g?.state ?? "no_feed";
  const tone = viewStale ? "neutral" : STATE_TONE[state];
  const f = g?.frame;
  const fAge = f ? f.age_s + (replay ? 0 : viewAge) : null;
  const fStale = viewStale || fAge == null || !!f?.stale;
  const link = g?.link;
  const linkStale = viewStale || (link?.tx_age_s != null && link.tx_age_s > STALE.link);
  const s = g?.sent;
  const sAge = s ? s.age_s + (replay ? 0 : viewAge) : null;
  const sStale = viewStale || sAge == null || sAge > STALE.fix;
  const run = g?.run;
  const proto = run?.protocol ?? link?.protocol;
  const crc = link?.crc_errors;
  const crcTone: Tone | undefined = link?.crc_recent ? "warn" : undefined;
  const srcLine = (() => {
    if (!s) return null;
    const parts: string[] = [T.fixSource[s.source] ?? s.source];
    if (s.source === "matcher" && s.inliers != null) parts.push(fill(T.inliers, { n: s.inliers }));
    if (s.source === "classical_single" && s.margin != null) parts.push(fill(T.margin, { m: s.margin.toFixed(2) }));
    if (s.source === "classical_filter" && s.mass != null) parts.push(fill(T.mass, { m: s.mass.toFixed(3) }));
    if (s.sigma_m != null) parts.push(fill(T.sigma, { m: s.sigma_m.toFixed(1) }));
    return parts;
  })();
  const notes: string[] = [];
  if (run?.protocol === "poori" && run.tx_log === "none" && run.source !== "offline") notes.push(T.notes.no_tx_log);
  if (!replay && g?.feed && !g.feed.connected && g.feed.error) notes.push(fill(T.notes.feed_down, { e: g.feed.error }));
  if (!replay && g?.feed?.warning) notes.push(g.feed.warning);
  if (!replay && g?.feed && g.feed.delay_s > 0.6) notes.push(fill(T.notes.delay, { s: `${g.feed.delay_s.toFixed(1)} s` }));
  if (g?.live_input) notes.push(T.notes.live_input);
  return (
    <div className="pointer-events-auto w-[284px] rounded-xl border border-white/[0.09] bg-[#0a1017]/[0.86] px-3.5 py-3 text-fg shadow-[0_8px_30px_rgba(0,0,0,0.35)] backdrop-blur-md" data-hud>
      <div className="flex h-7 items-center gap-2">
        <span className={clsx("size-2.5 shrink-0 rounded-full", TONE_DOT[tone], tone === "ok" && !viewStale && "shadow-[0_0_0_3px_rgba(52,211,153,0.18)]")} />
        <span className={clsx("min-w-0 flex-1 truncate font-semibold", viewStale ? "text-[12.5px] text-dim" : "text-[15px]", !viewStale && TONE_TEXT[tone])} data-state={state} data-view-stale={viewStale || undefined}>
          {viewStale ? fill(T.viewStale, { s: ageText(viewAge) }) : T.states[state] ?? state}
        </span>
        {proto && <span className="shrink-0 rounded-md bg-white/[0.07] px-1.5 py-0.5 text-[11px] font-medium text-muted">{T.protocol[proto] ?? proto}</span>}
        {run && run.source !== "unknown" && <span className="shrink-0 rounded-md bg-white/[0.07] px-1.5 py-0.5 text-[11px] text-muted">{T.source[run.source]}</span>}
      </div>
      <Sep />
      <Pair
        a={<Mini label={T.rx} value={fx(link?.rx_hz, 1)} unit="Hz" stale={linkStale || link?.rx_hz == null} hl={link?.rx_hz != null && link.rx_hz < 1 ? "warn" : undefined} title={link?.rx_from ?? undefined} />}
        b={<Mini label={T.tx} value={fx(link?.tx_hz, 1)} unit="Hz" stale={linkStale || link?.tx_hz == null} />}
      />
      <Pair
        a={<Mini label={T.crc} value={crc == null ? "—" : String(crc)} stale={linkStale || crc == null} hl={crcTone} unit="" title={T.crcHint} />}
        b={<Mini label={T.fixRate} value={fx(link?.fix_hz, 1)} unit="Hz" stale={linkStale || link?.fix_hz == null} />}
      />
      <Sep />
      <Row label={T.agl} value={fx(f?.agl_m, 0)} unit="m" stale={fStale} title={fStale && fAge != null ? fill(T.ago, { s: ageText(fAge) }) : undefined} />
      <Row label={T.heading} value={f?.yaw != null ? fx(((f.yaw % 360) + 360) % 360, 0) : "—"} unit="°" stale={fStale} />
      <Row label={T.speed} value={fx(f?.speed_mps, 1)} unit="m/s" stale={fStale} />
      <Row label={T.latency} value={fx(f?.t_match_ms, 0)} unit="ms" stale={fStale} title={f?.t_frame_ms != null ? `${fx(f.t_frame_ms, 0)} ms` : undefined} />
      {/* always there, so nothing below moves when it fills */}
      <div className="flex h-[16px] items-center justify-end text-[11px] text-dim" data-frame-age>
        {fStale && fAge != null ? fill(T.ago, { s: ageText(fAge) }) : ""}
      </div>
      <Sep />
      <Row label={T.lastFix} value={s ? ageText(sAge) : "—"} stale={sStale} hl={s && !sStale ? "ok" : undefined} unit="" />
      <div className={clsx("flex h-[20px] items-center gap-1.5 truncate text-[11.5px]", sStale ? "text-dim" : "text-muted")} data-fix-source>
        {srcLine ? (
          <>
            {s && !s.confirmed && (
              <span className="shrink-0 rounded bg-warn-soft px-1 text-[10.5px] text-warn" title={T.rebuiltHint}>
                {T.rebuilt}
              </span>
            )}
            <span className="truncate" dir="auto">
              {srcLine.join(" · ")}
            </span>
          </>
        ) : (
          <span className="text-dim">{T.noFix}</span>
        )}
      </div>
      <Row label={T.inputToFix} value={fx(s?.err_m, 1)} unit="m" stale={sStale || s?.err_m == null} />
      {notes.length > 0 && (
        <div className="mt-2 space-y-1 border-t border-white/[0.07] pt-2">
          {notes.map((n) => (
            <p key={n} className="text-[11.5px] leading-[1.45] text-muted">
              {n}
            </p>
          ))}
        </div>
      )}
      <button className="mt-1.5 flex h-6 w-full items-center gap-1.5 text-[11.5px] text-dim hover:text-muted" onClick={() => setOpen(!open)} aria-expanded={open}>
        <Info className="size-3.5" />
        {T.details}
        <ChevronDown className={clsx("ms-auto size-3.5 transition-transform", open && "rotate-180")} />
      </button>
      {open && <Details live={live} i18n={i18n} />}
    </div>
  );
});

function Details({ live, i18n }: { live: LiveView | null; i18n: I18n }) {
  const T = i18n.t.live;
  const g = live?.ground;
  const st = (live?.status ?? {}) as Record<string, unknown>;
  const kv = (k: string, v: ReactNode) => (
    <div className="flex justify-between gap-3 py-0.5">
      <span className="shrink-0 text-dim">{k}</span>
      <span className="min-w-0 truncate text-end font-mono text-[11px] text-muted" dir="ltr">
        {v}
      </span>
    </div>
  );
  return (
    <div className="mt-1 space-y-0.5 text-[11.5px]" data-details>
      {kv(T.runFolder, g?.run?.dir ?? "—")}
      {g?.run?.label && kv(T.config, g.run.label)}
      {kv(T.matcherName, g?.run?.matcher ?? g?.frame?.matcher ?? "—")}
      {kv(T.bridge, g?.feed.bridge ? T.on : T.off)}
      {typeof st.state === "string" && kv(T.phase, st.state)}
      {g?.masih && kv(T.masih, g.masih.state)}
      {g?.frame && kv("frame", `${g.frame.index} · ${g.frame.status}${g.frame.reason ? ` · ${g.frame.reason}` : ""}`)}
      {!!g?.feed.log?.length && (
        <div className="pt-1">
          <div className="text-dim">{T.log}</div>
          {g.feed.log.map((l) => (
            <div key={l} className="truncate font-mono text-[10.5px] text-muted" dir="ltr" title={l}>
              {l}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
