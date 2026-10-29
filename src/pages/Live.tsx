import clsx from "clsx";
import { Activity, Camera, ChevronDown, Compass, Gauge, Map as MapIcon, Mountain, Radio, Satellite, Unplug, Waves } from "lucide-react";
import { useEffect, useMemo, useState, type ReactNode } from "react";

import { MapView } from "../components/MapView";
import { TimeChart } from "../components/TimeChart";
import { Badge, BidiText, Button, Card, Dot, KV, Mono } from "../components/ui";
import { useI18n } from "../i18n";
import { api } from "../lib/api";
import { useBoard, useStore } from "../lib/store";

type Tone = "ok" | "warn" | "crit" | "info" | "accent" | "neutral";

function Tile({ icon, label, value, unit, sub, tone = "neutral" }: { icon: ReactNode; label: ReactNode; value: ReactNode; unit?: ReactNode; sub?: ReactNode; tone?: Tone }) {
  return (
    <div
      className={clsx(
        "flex min-w-0 flex-col gap-1.5 rounded-xl border bg-card p-3.5",
        tone === "crit" ? "border-crit/45" : tone === "warn" ? "border-warn/40" : tone === "ok" ? "border-ok/30" : "border-line",
      )}
    >
      <span className="flex items-center gap-1.5 text-[12.5px] text-muted">
        {icon}
        {label}
      </span>
      <span className="flex items-baseline gap-1.5">
        <span
          className={clsx(
            "text-[24px] font-bold leading-none tabular-nums",
            tone === "crit" && "text-crit",
            tone === "warn" && "text-warn",
            tone === "ok" && "text-ok",
            tone === "info" && "text-info",
            tone === "accent" && "text-accent",
          )}
        >
          {value}
        </span>
        {unit && <span className="text-[12px] text-dim">{unit}</span>}
      </span>
      {sub && <span className="truncate text-[12px] text-dim">{sub}</span>}
    </div>
  );
}

const STATE_TONE: Record<string, Tone> = { TRACKING: "ok", LOST_WAIT: "warn", MASIH_SEARCH: "info", MASIH_CONFIRM: "accent" };

export default function LivePage() {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const board = useBoard();
  const live = useStore((s) => (board ? s.live[board.key] : undefined));
  const platform = useStore((s) => s.appInfo?.platform ?? "");
  const [raw, setRaw] = useState(false);
  const [more, setMore] = useState(false);
  const [map, setMap] = useState(false);
  const key = board?.key;

  useEffect(() => {
    if (!key) return;
    void api.startLive(key).catch(() => {});
    return () => {
      void api.stopLive(key).catch(() => {});
    };
  }, [key]);

  const history = live?.history;
  const chart = useMemo(() => {
    const h = history ?? [];
    return {
      times: h.map((p) => p.t),
      hz: h.map((p) => p.hz),
      tel: h.map((p) => p.tel),
      match: h.map((p) => (p.match == null ? null : p.match * 100)),
    };
  }, [history]);

  if (!board?.snapshot) return null;
  const v = live?.view ?? null;
  const st = (v?.status ?? {}) as Record<string, unknown>;
  const tel = (v?.telemetry ?? {}) as Record<string, unknown>;
  const n = (x: unknown) => (typeof x === "number" && Number.isFinite(x) ? x : null);
  const hz = v?.mohajer_hz ?? null;
  const hzTone: Tone = hz == null ? "neutral" : hz >= 80 ? "ok" : hz > 0.5 ? "warn" : "crit";
  const hzLabel = hz == null ? "—" : hz >= 80 ? t.live.healthy : hz > 0.5 ? t.live.low : t.live.silent;
  const state = typeof tel.state === "string" ? tel.state : null;
  const tileUrl = api.tileUrl(board.key, platform);
  const camErr = typeof st.camera_error === "string" && st.camera_error ? st.camera_error : null;
  const phases = Object.entries(v?.phases ?? {}).sort((a, b) => b[1] - a[1]);

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-[22px] font-bold leading-tight">{t.live.title}</h1>
          <p className="mt-1 text-[13px] text-muted">{t.live.subtitle}</p>
        </div>
        {v?.streaming ? (
          <Badge tone="ok">
            <Dot tone="ok" pulse />
            {t.live.streaming}
          </Badge>
        ) : v?.error ? (
          <Badge tone="crit">
            <Unplug className="size-3.5" />
            {t.live.stopped}
          </Badge>
        ) : (
          <Badge tone="accent">
            <Dot tone="accent" pulse />
            {t.live.connecting}
          </Badge>
        )}
      </div>
      {v?.error && !v.streaming && (
        <div className="rounded-xl border border-crit/35 bg-crit-soft px-4 py-3">
          <div className="flex items-center gap-2 text-[14px] font-semibold text-crit">
            <Unplug className="size-4" />
            {t.live.bridgeDown}
          </div>
          <p className="mt-1 text-[13px] text-muted">
            <BidiText text={t.live.bridgeHint} />
          </p>
          <div className="mt-1 text-[12px] text-dim">
            <Mono>{v.error.message}</Mono>
          </div>
        </div>
      )}
      <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
        <Tile icon={<Radio className="size-3.5" />} label={t.live.mohajer} value={hz == null ? "—" : f.num(hz, 0)} unit="Hz" tone={hzTone} sub={`${hzLabel} · ${v?.serial_kbps != null ? `${f.num(v.serial_kbps, 1)} kb/s` : "—"}`} />
        <Tile
          icon={<Compass className="size-3.5" />}
          label={t.live.masih}
          value={state ? t.live.states[state] ?? state : "—"}
          tone={state ? STATE_TONE[state] ?? "neutral" : "neutral"}
          sub={typeof tel.matcher === "string" ? tel.matcher : undefined}
        />
        <Tile
          icon={<Activity className="size-3.5" />}
          label={t.live.matchRatio}
          value={v?.match_ratio != null ? f.pct(v.match_ratio * 100) : "—"}
          tone={v?.match_ratio == null ? "neutral" : v.match_ratio >= 0.5 ? "ok" : v.match_ratio > 0.1 ? "warn" : "crit"}
          sub={n(tel.seconds_since_match) != null ? `${f.num(n(tel.seconds_since_match), 1)} ${t.common.seconds} ${t.live.sinceMatch} · ${f.int(n(tel.stable_matches))} ${t.live.stable}` : undefined}
        />
      </div>
      <Card title={t.live.chartRates} icon={<Satellite className="size-4" />}>
        <TimeChart
          times={chart.times}
          height={160}
          series={[
            { label: t.live.mohajer, color: "#22d3ee", values: chart.hz },
            { label: t.live.telemetryRate, color: "#a78bfa", values: chart.tel },
          ]}
        />
      </Card>
      <div className="flex flex-wrap items-center gap-3">
        <button className="flex items-center gap-1.5 text-[13px] font-medium text-muted hover:text-fg" onClick={() => setMore(!more)} aria-expanded={more}>
          <ChevronDown className={clsx("size-4 transition-transform", more && "rotate-180")} />
          {t.status.technical}
        </button>
        <Button size="sm" variant={map ? "secondary" : "ghost"} icon={<MapIcon className="size-3.5" />} onClick={() => setMap(!map)}>
          {t.live.satellite}
        </Button>
      </div>
      {map && (
        <Card title={t.live.insTrack} icon={<MapIcon className="size-4" />} pad={false}>
          <div className="h-[460px] p-2">
            <MapView track={live?.track ?? []} tileUrl={tileUrl} basemap={api.basemapUrl(platform || "linux")} labels={{ follow: t.live.follow, satellite: t.live.satellite, ins: t.live.insTrack, match: t.live.matchPoints }} />
          </div>
          {!tileUrl && <p className="px-4 pb-3 text-[12px] text-dim">{t.live.noTiles}</p>}
        </Card>
      )}
      {more && (
        <div className="grid grid-cols-1 gap-5 xl:grid-cols-[1fr_1fr]">
          <div className="grid grid-cols-2 gap-3 self-start">
            <Tile icon={<Mountain className="size-3.5" />} label={t.live.agl} value={n(tel.agl_m) != null ? f.int(n(tel.agl_m)) : "—"} unit="m" tone="info" />
            <Tile
              icon={<Camera className="size-3.5" />}
              label={t.live.camDt}
              value={n(tel.camera_serial_dt_ms) != null ? f.num(n(tel.camera_serial_dt_ms), 1) : "—"}
              unit="ms"
              tone={camErr ? "crit" : "neutral"}
              sub={camErr ? `${t.live.cameraError}: ${camErr}` : undefined}
            />
            <Tile icon={<Waves className="size-3.5" />} label={t.live.telemetryRate} value={v?.telemetry_hz != null ? f.num(v.telemetry_hz, 1) : "—"} unit="Hz" sub={v ? fill(t.live.messages, { n: f.int(v.messages) }) : undefined} />
          </div>
          <Card title={t.live.phase} icon={<Gauge className="size-4" />}>
            <div className="mb-2 text-[15px] font-semibold">
              <BidiText text={typeof st.state === "string" ? st.state : t.live.waiting} />
            </div>
            <dl className="divide-y divide-line/60">
              <KV k={t.live.offsets}>
                <span className="tabular-nums text-muted">
                  {n(tel.offset_n) != null ? `${f.num(n(tel.offset_n), 1)} m ${t.live.north} · ${f.num(n(tel.offset_e), 1)} m ${t.live.east}` : "—"}
                </span>
              </KV>
              <KV k={t.live.insJumps}>{n(tel.ins_jumps) != null ? f.int(n(tel.ins_jumps)) : "—"}</KV>
              <KV k={t.live.invalid}>
                <span className={clsx((v?.invalid_per_s ?? 0) > 0 && "text-warn")}>{v?.invalid_per_s != null ? f.num(v.invalid_per_s, 1) : "—"}</span>
              </KV>
            </dl>
            {phases.length > 0 && (
              <div className="mt-3">
                <div className="mb-1 text-[12px] text-dim">{t.live.phases}</div>
                <div className="flex flex-wrap gap-1">
                  {phases.slice(0, 8).map(([p, c]) => (
                    <Badge key={p}>
                      <bdi>{p}</bdi> · {f.int(c)}
                    </Badge>
                  ))}
                </div>
              </div>
            )}
          </Card>
          <Card title={t.live.chartMatch} icon={<Activity className="size-4" />}>
            <TimeChart times={chart.times} height={120} yMax={100} series={[{ label: "%", color: "#34d399", values: chart.match }]} />
          </Card>
        </div>
      )}
      {more && (
      <Card
          title={
            <button className="flex items-center gap-2" onClick={() => setRaw(!raw)}>
              <ChevronDown className={clsx("size-4 transition-transform", raw && "rotate-180")} />
              {t.live.raw}
            </button>
          }
          pad={raw}
        >
          {raw && (
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-2" dir="ltr">
              <pre className="max-h-80 overflow-auto rounded-lg bg-bg/60 p-3 font-mono text-[11.5px] text-fg/85">{JSON.stringify(v?.status ?? null, null, 2)}</pre>
              <pre className="max-h-80 overflow-auto rounded-lg bg-bg/60 p-3 font-mono text-[11.5px] text-fg/85">{JSON.stringify(v?.telemetry ?? null, null, 2)}</pre>
            </div>
          )}
        </Card>
      )}
    </div>
  );
}
