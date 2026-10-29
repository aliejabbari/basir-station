import clsx from "clsx";
import { Aperture, Camera as CameraIcon, CheckCircle2, CircleStop, Crosshair, Hand, Play, RotateCcw, Sigma, TriangleAlert, Undo2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

import { clampCenter, Loupe, loupeSize, useLiveFrames, type LoupeZoom } from "../components/CameraView";

import { Badge, Button, Card, Dialog, EmptyState, Field, inputCls, Mono, PageHeader, Segmented, Switch } from "../components/ui";
import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useBoard, useStore } from "../lib/store";
import type { CalibResult, CameraReady, CameraState, Calibration, ErrorInfo } from "../lib/types";

const PRESETS = {
  flight: { gain: "", exposure_us: "" },
  calib: { gain: "1 16", exposure_us: "180 8000" },
} as const;

type Preset = keyof typeof PRESETS;

const isoDate = () => new Date().toISOString().slice(0, 10);

export function CameraPage() {
  const { t, f, fill } = useI18n();
  const board = useBoard();
  const appInfo = useStore((s) => s.appInfo);
  const toast = useStore((s) => s.toast);
  const requestAction = useStore((s) => s.requestAction);
  const key = board?.key ?? "";
  const plat = appInfo?.platform ?? "linux";
  const [ready, setReady] = useState<CameraReady | null>(null);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [preset, setPreset] = useState<Preset>("calib");
  const [askPw, setAskPw] = useState(false);
  const [pw, setPw] = useState("");
  const [st, setSt] = useState<CameraState | null>(null);
  const [crop, setCrop] = useState<{ x: number; y: number } | null>(null);
  const [zoom, setZoom] = useState<LoupeZoom>(2);
  const [loupeOn, setLoupeOn] = useState(true);
  const [result, setResult] = useState<CalibResult | null>(null);
  const [label, setLabel] = useState("");
  const running = !!ready?.ready;

  // the page owns the camera: leaving it (or the board) gives the camera back to BASIR
  useEffect(() => {
    if (!key) return;
    void api.cameraRunning(key).then((r) => r && setReady(r));
    return () => {
      void api.cameraStop(key);
    };
  }, [key]);

  const start = async (password: string | null) => {
    setStarting(true);
    setError(null);
    try {
      const r = await api.cameraStart(key, PRESETS[preset], password, password == null);
      setReady(r);
      setAskPw(false);
      if (!r.ready) setError({ code: r.error ?? "camera", message: r.detail ?? r.error ?? "" });
    } catch (e) {
      const err = asError(e);
      if (err.code === "sudo.needed" || err.code === "sudo.rejected") setAskPw(true);
      else setError(err);
    } finally {
      setStarting(false);
    }
  };

  const stop = async () => {
    await api.cameraStop(key);
    setReady(null);
    setSt(null);
  };

  // state at ~4 Hz while running
  useEffect(() => {
    if (!running) return;
    let live = true;
    const tick = async () => {
      while (live) {
        try {
          const s = await api.cameraCall<CameraState>(key, "/state");
          if (live) setSt(s);
          if (s.solve.state === "done" && live) {
            const r = await api.cameraCall<CalibResult>(key, "/result");
            if (!r.http_status) setResult(r);
          }
        } catch {
          /* the next tick tries again */
        }
        await new Promise((r) => setTimeout(r, 250));
      }
    };
    void tick();
    return () => {
      live = false;
    };
  }, [running, key]);

  // label default: the board's camera name (TAKI, 2PORT …) from its current label, today's date
  useEffect(() => {
    if (label || !board?.snapshot) return;
    const cur = board.snapshot.report.builds?.builds.flatMap((b) => b.configs).find((c) => c.path === ready?.config)?.label ?? null;
    const head = cur?.split("_")[0] ?? (board.snapshot.report.identity?.hostname ?? "BOARD").toUpperCase().replace(/[^A-Z0-9]/g, "");
    setLabel(`${head}_${isoDate()}_HADI1`);
  }, [board, ready, label]);

  const post = useCallback(
    async (path: string, body: unknown = {}) => {
      try {
        const r = await api.cameraCall<{ http_status?: number; reason?: string }>(key, path, body);
        if (r.http_status) toast({ kind: "warn", title: t.camera.refused, body: t.camera.reasons[r.reason as keyof typeof t.camera.reasons] ?? r.reason });
      } catch (e) {
        toast({ kind: "error", title: t.camera.failed, body: asError(e).message });
      }
    },
    [key, toast, t],
  );

  const apply = async () => {
    if (!result || !ready?.config) return;
    const c = result.chosen;
    const sigma = Math.max(result.halves_sigma.cx ?? 0, result.halves_sigma.cy ?? 0) || null;
    const calibration: Calibration = {
      ...c,
      method: result.used,
      views: result.views_used.length,
      width: result.image_size[0],
      height: result.image_size[1],
      sigma_px: sigma,
      date: isoDate(),
    };
    await stop(); // BASIR gets the camera back before it restarts on the new values
    requestAction(key, { kind: "apply_calibration", config: ready.config, label, calibration });
  };

  // the next frame replaces the shown one only once it has fully arrived: no blank flashes
  const preview = useLiveFrames(running && key ? (n) => api.cameraUrl(key, `/preview.jpg?w=1100&q=85&n=${n}`, plat) : null);

  if (!board) return null;
  const W = st?.size[0] ?? ready?.size[0] ?? 1456;
  const H = st?.size[1] ?? ready?.size[1] ?? 1088;
  const centre = crop ?? clampCenter({ x: W / 2, y: H / 2 }, loupeSize(zoom), W, H);
  const kv = board.snapshot?.report.builds?.builds.flatMap((b) => b.configs).find((c) => c.path === ready?.config)?.kv ?? null;
  const oldCx = Number(kv?.["map.lens_cx"] ?? NaN);
  const oldCy = Number(kv?.["map.lens_cy"] ?? NaN);

  return (
    <div>
      <PageHeader
        title={t.camera.title}
        subtitle={t.camera.subtitle}
        actions={
          running ? (
            <Button variant="danger" icon={<CircleStop className="size-4" />} onClick={() => void stop()}>
              {t.camera.stop}
            </Button>
          ) : null
        }
      />
      {!running && (
        <Card>
          <div className="grid gap-4 md:grid-cols-[1fr_auto] md:items-end">
            <div className="space-y-3 text-[13px]">
              <p>{t.camera.intro}</p>
              <p className="text-muted">{t.camera.serviceNote}</p>
              <div>
                <div className="mb-1.5 text-[12.5px] text-dim">{t.camera.exposure}</div>
                <Segmented
                  value={preset}
                  onChange={setPreset}
                  options={[
                    { value: "calib", label: t.camera.presets.calib },
                    { value: "flight", label: t.camera.presets.flight },
                  ]}
                />
              </div>
            </div>
            <Button variant="primary" icon={<Play className="size-4" />} busy={starting} onClick={() => void start(null)}>
              {t.camera.start}
            </Button>
          </div>
          {error && (
            <div className="mt-4 rounded-lg border border-crit/40 bg-crit-soft px-3 py-2 text-[13px] text-crit">
              <div className="font-medium">{t.camera.errors[error.code as keyof typeof t.camera.errors] ?? t.camera.failed}</div>
              {error.message && <Mono className="mt-1 block whitespace-pre-wrap text-[11.5px]">{error.message}</Mono>}
            </div>
          )}
        </Card>
      )}

      {running && (
        <div className="grid gap-4 xl:grid-cols-[1fr_400px]">
          <div className="space-y-3">
            <div className="flex flex-wrap items-center gap-2">
              <Segmented
                value={st?.mode ?? "focus"}
                onChange={(m) => void post("/mode", { mode: m })}
                options={[
                  { value: "focus", label: t.camera.modes.focus },
                  { value: "calib", label: t.camera.modes.calib },
                ]}
              />
              <span className="text-[12px] text-dim">
                {st ? `${f.num(st.fps, 1)} fps · ${t.camera.brightness} ${f.num(st.brightness.mean, 0)}` : "…"}
              </span>
              {!ready?.opencv && <Badge tone="warn">{t.camera.noOpencv}</Badge>}
            </div>
            <div className="relative overflow-hidden rounded-xl border border-line bg-black" dir="ltr" style={{ aspectRatio: `${W} / ${H}` }}>
              {preview.src && (
                <img
                  src={preview.src}
                  className="block size-full cursor-crosshair select-none"
                  alt=""
                  draggable={false}
                  onClick={(e) => {
                    const r = (e.target as HTMLImageElement).getBoundingClientRect();
                    setLoupeOn(true);
                    setCrop(clampCenter({ x: ((e.clientX - r.left) / r.width) * W, y: ((e.clientY - r.top) / r.height) * H }, loupeSize(zoom), W, H));
                  }}
                />
              )}
              {st && <Overlay st={st} W={W} H={H} />}
              {loupeOn && (
                <svg viewBox={`0 0 ${W} ${H}`} className="pointer-events-none absolute inset-0 size-full">
                  <rect x={centre.x - loupeSize(zoom) / 2} y={centre.y - loupeSize(zoom) / 2} width={loupeSize(zoom)} height={loupeSize(zoom)} fill="none" stroke="#fff" strokeWidth={3} strokeDasharray="10 6" />
                </svg>
              )}
            </div>
            <p className="text-[11.5px] text-dim">{t.camera.clickToZoom}</p>
          </div>

          <div className="space-y-3">
            {loupeOn ? (
              <Loupe center={centre} setCenter={setCrop} zoom={zoom} setZoom={(z) => { setZoom(z); setCrop(clampCenter(centre, loupeSize(z), W, H)); }} W={W} H={H} url={(p) => api.cameraUrl(key, p, plat)} onClose={() => setLoupeOn(false)} />
            ) : (
              <Button size="sm" onClick={() => setLoupeOn(true)}>{t.camera.showLoupe}</Button>
            )}
            {st?.mode !== "calib" ? (
              <Card title={t.camera.focusTitle} icon={<Aperture className="size-4" />} actions={<Button size="sm" icon={<RotateCcw className="size-3.5" />} onClick={() => void post("/focus_reset")}>{t.camera.resetPeaks}</Button>}>
                <div className="space-y-2.5">
                  {(st?.focus.regions ?? []).map((r) => {
                    const pct = r.peak > 0 ? Math.min(100, (100 * r.score) / r.peak) : 0;
                    return (
                      <div key={r.name}>
                        <div className="flex justify-between text-[12.5px]">
                          <span>{t.camera.regions[r.name]}</span>
                          <span className={clsx(pct >= 95 ? "text-ok" : pct >= 80 ? "text-warn" : "text-muted")}>{f.pct(pct, 0)}</span>
                        </div>
                        <div className="mt-1 h-2 overflow-hidden rounded-full bg-raised">
                          <div className={clsx("h-full rounded-full transition-all", pct >= 95 ? "bg-ok" : pct >= 80 ? "bg-warn" : "bg-accent")} style={{ width: `${pct}%` }} />
                        </div>
                      </div>
                    );
                  })}
                  <CornerBalance st={st} />
                  <p className="text-[12px] text-muted">{t.camera.focusHint}</p>
                </div>
              </Card>
            ) : (
              <Card title={t.camera.calibTitle} icon={<Crosshair className="size-4" />}>
                <div className="space-y-3 text-[13px]">
                  <div>
                    <div className="flex justify-between">
                      <span>{fill(t.camera.views, { n: f.int(st.views.count), target: f.int(st.views.target) })}</span>
                      <span className="text-muted">{fill(t.camera.covered, { pct: f.num(st.coverage.covered_pct, 0) })}</span>
                    </div>
                    <div className="mt-1 h-2 overflow-hidden rounded-full bg-raised">
                      <div className="h-full rounded-full bg-accent" style={{ width: `${Math.min(100, (100 * st.views.count) / Math.max(1, st.views.target))}%` }} />
                    </div>
                  </div>
                  <Switch checked={st.views.auto} onChange={(v) => void post("/auto", { on: v })} label={t.camera.auto} />
                  <div className="flex flex-wrap gap-2">
                    <Button size="sm" icon={<Hand className="size-3.5" />} disabled={!st.detect.found} onClick={() => void post("/capture")}>
                      {t.camera.capture}
                    </Button>
                    <Button size="sm" icon={<Undo2 className="size-3.5" />} disabled={!st.views.count} onClick={() => void post("/undo")}>
                      {t.camera.undo}
                    </Button>
                    <Button size="sm" icon={<RotateCcw className="size-3.5" />} disabled={!st.views.count} onClick={() => void post("/reset")}>
                      {t.camera.restart}
                    </Button>
                  </div>
                  <ul className="space-y-1">
                    {st.tips.map((tip) => (
                      <li key={tip} className={clsx("flex items-start gap-1.5 text-[12.5px]", tip === "enough_views" ? "text-ok" : "text-muted")}>
                        {tip === "enough_views" ? <CheckCircle2 className="mt-0.5 size-3.5 shrink-0" /> : <TriangleAlert className="mt-0.5 size-3.5 shrink-0 text-warn" />}
                        {t.camera.tips[tip as keyof typeof t.camera.tips] ?? tip}
                      </li>
                    ))}
                  </ul>
                  <Button
                    variant="primary"
                    className="w-full"
                    icon={<Sigma className="size-4" />}
                    busy={st.solve.state === "running"}
                    disabled={st.views.count < 12}
                    onClick={() => {
                      setResult(null);
                      void post("/solve");
                    }}
                  >
                    {t.camera.solve}
                  </Button>
                  {st.solve.state === "failed" && <div className="text-[12.5px] text-crit">{st.solve.error}</div>}
                </div>
              </Card>
            )}

            {result && (
              <Card title={t.camera.result} icon={<CameraIcon className="size-4" />}>
                <div className="space-y-2 text-[13px]">
                  <div className={clsx("rounded-lg px-3 py-2 font-medium", result.chosen.rms <= 0.5 ? "bg-ok-soft text-ok" : "bg-warn-soft text-warn")}>
                    {fill(t.camera.rms, { rms: f.num(result.chosen.rms, 2), n: f.int(result.views_used.length), method: t.camera.methods[result.used] })}
                  </div>
                  <table className="w-full text-[12.5px]" dir="ltr">
                    <tbody>
                      {(["fx", "fy", "cx", "cy"] as const).map((k) => (
                        <tr key={k}>
                          <td className="py-0.5 text-dim">{k}</td>
                          <td className="mono">{result.chosen[k].toFixed(2)}</td>
                          <td className="mono text-dim">±{(result.halves_sigma[k] ?? 0).toFixed(2)}</td>
                          <td className="mono text-dim">
                            {k === "cx" && Number.isFinite(oldCx) ? `Δ ${(result.chosen.cx - oldCx).toFixed(1)}` : k === "cy" && Number.isFinite(oldCy) ? `Δ ${(result.chosen.cy - oldCy).toFixed(1)}` : ""}
                          </td>
                        </tr>
                      ))}
                      <tr>
                        <td className="py-0.5 text-dim">FOV</td>
                        <td className="mono" colSpan={3}>
                          {result.chosen.fov_x.toFixed(2)}° × {result.chosen.fov_y.toFixed(2)}°
                        </td>
                      </tr>
                      <tr>
                        <td className="py-0.5 text-dim">dist</td>
                        <td className="mono text-[11px]" colSpan={3}>
                          {result.chosen.dist.map((d) => d.toFixed(4)).join(", ")}
                        </td>
                      </tr>
                    </tbody>
                  </table>
                  {result.flatness_mm != null && <div className="text-[12px] text-muted">{fill(t.camera.flatness, { mm: f.num(result.flatness_mm, 2) })}</div>}
                  <Field label={t.camera.label} hint={t.camera.labelHint}>
                    <input className={inputCls + " mono"} dir="ltr" value={label} onChange={(e) => setLabel(e.target.value.toUpperCase().replace(/[^A-Z0-9_-]/g, ""))} />
                  </Field>
                  {ready?.config && (
                    <div className="text-[12px] text-muted">
                      {t.camera.into} <Mono>{ready.config}</Mono>
                    </div>
                  )}
                  <Button variant="primary" className="w-full" icon={<CheckCircle2 className="size-4" />} disabled={!/^[A-Z0-9]{2,}_\d{4}-\d{2}-\d{2}_[A-Z0-9]+$/.test(label) || !ready?.config} onClick={() => void apply()}>
                    {t.camera.apply}
                  </Button>
                </div>
              </Card>
            )}
          </div>
        </div>
      )}

      {!running && !error && !starting && board.snapshot && (
        <div className="mt-4">
          <EmptyState icon={<CameraIcon className="size-8" />} title={t.camera.offTitle} hint={t.camera.offHint} />
        </div>
      )}

      <Dialog
        open={askPw}
        onClose={() => setAskPw(false)}
        title={t.camera.sudoTitle}
        footer={
          <>
            <Button onClick={() => setAskPw(false)}>{t.common.cancel}</Button>
            <Button variant="primary" busy={starting} onClick={() => void start(pw)}>
              {t.camera.start}
            </Button>
          </>
        }
      >
        <div className="space-y-3 text-[13px]">
          <p>{t.camera.sudoHint}</p>
          <input type="password" className={inputCls} value={pw} onChange={(e) => setPw(e.target.value)} autoFocus />
        </div>
      </Dialog>
    </div>
  );
}

function Overlay({ st, W, H }: { st: CameraState; W: number; H: number }) {
  const { t } = useI18n();
  const d = st.detect;
  return (
    <svg viewBox={`0 0 ${W} ${H}`} className="pointer-events-none absolute inset-0 size-full">
      {st.mode === "focus" &&
        st.focus.regions.map((r) => {
          const pct = r.peak > 0 ? r.score / r.peak : 0;
          const col = pct >= 0.95 ? "#34d399" : pct >= 0.8 ? "#f59e0b" : "#22d3ee";
          return (
            <g key={r.name}>
              <rect x={r.rect[0]} y={r.rect[1]} width={r.rect[2]} height={r.rect[3]} fill="none" stroke={col} strokeWidth={3} />
              <text x={r.rect[0] + 8} y={r.rect[1] + 30} fill={col} fontSize={26} fontWeight={600}>
                {t.camera.regions[r.name]} {Math.round(pct * 100)}%
              </text>
            </g>
          );
        })}
      {st.mode === "calib" && (
        <>
          {st.coverage.grid.map((row, i) =>
            row.map((n, j) => (
              <rect
                key={`${i}-${j}`}
                x={(j * W) / st.coverage.cols}
                y={(i * H) / st.coverage.rows}
                width={W / st.coverage.cols}
                height={H / st.coverage.rows}
                fill={n > 0 ? "#34d399" : "#f43f5e"}
                fillOpacity={n > 0 ? Math.min(0.28, 0.08 + n * 0.04) : 0.1}
                stroke="#000"
                strokeOpacity={0.25}
              />
            )),
          )}
          {d.found && d.corners.map(([x, y], i) => <circle key={i} cx={x} cy={y} r={7} fill={d.still ? "#34d399" : "#f59e0b"} stroke="#000" strokeWidth={1.5} />)}
        </>
      )}
    </svg>
  );
}

/** The four corners against each other: a tilted lens or sensor shows as one corner far behind. */
function CornerBalance({ st }: { st: CameraState | null }) {
  const { t, f, fill } = useI18n();
  const cs = (st?.focus.regions ?? []).filter((r) => r.name !== "centre" && r.score > 0);
  if (cs.length < 4) return null;
  const hi = Math.max(...cs.map((r) => r.score));
  const lo = Math.min(...cs.map((r) => r.score));
  const spread = hi > 0 ? (100 * (hi - lo)) / hi : 0;
  const worst = cs.find((r) => r.score === lo);
  return (
    <div className={clsx("rounded-lg px-2.5 py-1.5 text-[12px]", spread <= 25 ? "bg-ok-soft text-ok" : "bg-warn-soft text-warn")}>
      {spread <= 25 ? fill(t.camera.balanced, { pct: f.num(spread, 0) }) : fill(t.camera.unbalanced, { pct: f.num(spread, 0), corner: worst ? t.camera.regions[worst.name] : "" })}
    </div>
  );
}

export default CameraPage;
