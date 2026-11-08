// The steps of the new-board wizard. Each one shows what to do, does what the Station can do itself,
// checks the result and tells the wizard (`onOk`) when the check passes.

import clsx from "clsx";
import { CheckCircle2, CircleAlert, CircleHelp, Copy, ExternalLink, FolderOpen, HardDriveDownload, Loader2, Play, Plug, RefreshCw, Terminal, TriangleAlert, Usb, XCircle } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n";
import { api, asError } from "../../lib/api";
import { connectProfile } from "../../lib/connect";
import { useStore } from "../../lib/store";
import type {
  AddrCheck,
  ArchivePlan,
  ArchiveSet,
  CarrierId,
  CarrierInfo,
  ConfigSummary,
  FlashPlan,
  FlashRequest,
  JobProgress,
  KitCheck,
  LocalArchive,
  MapCopyProgress,
  PreparePlan,
  Profile,
  RecoveryDevice,
  Setup,
  SetupItem,
  WizardEnv,
  WizardState,
} from "../../lib/types";
import { ConfigSettingsForm } from "../ConfigSettings";
import { SoftwareCopyDialog } from "../Setup";
import { Badge, BidiText, Button, Field, inputCls, Mono, Segmented } from "../ui";
import { CameraArt, CameraDriverArt, CarrierPicture, ConfigArt, DemArt, FirstBootArt, FlashArt, IdentityArt, KitArt, MapsArt, RecoveryArt, ServicesArt, SoftwareArt, SummaryArt } from "./WizardArt";
import { BuildPanel, CameraSoftwarePanel, CaptureTest, CleanupPanel, FinalReadiness, OwnersPanel, PathPanel, RestartLoopBanner, usePaths } from "./WizardAuto";

export interface StepProps {
  w: WizardState;
  update: (p: Partial<WizardState>) => void;
  setData: (k: string, v: unknown) => void;
  env: WizardEnv;
  carrier: CarrierInfo | null;
  onOk: (ok: boolean) => void;
  /** Show this step's illustration. */
  art: (node: ReactNode) => void;
}

// ─────────────────────────── shared pieces ───────────────────────────

function useNow(ms = 1000) {
  const [now, setNow] = useState(Date.now() / 1000);
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now() / 1000), ms);
    return () => window.clearInterval(id);
  }, [ms]);
  return now;
}

function Panel({ children, tone, className }: { children: ReactNode; tone?: "ok" | "warn" | "crit" | "info"; className?: string }) {
  return (
    <div
      className={clsx(
        "rounded-xl border p-3.5 text-[13px]",
        tone === "ok" && "border-ok/35 bg-ok-soft",
        tone === "warn" && "border-warn/35 bg-warn-soft",
        tone === "crit" && "border-crit/35 bg-crit-soft",
        tone === "info" && "border-info/30 bg-info-soft",
        !tone && "border-line bg-card",
        className,
      )}
    >
      {children}
    </div>
  );
}

function Line({ state, children }: { state: "ok" | "warn" | "fail" | "unknown" | "busy"; children: ReactNode }) {
  return (
    <div className="flex items-start gap-2 py-1">
      <span className="mt-0.5">
        {state === "ok" && <CheckCircle2 className="size-4 text-ok" />}
        {state === "warn" && <TriangleAlert className="size-4 text-warn" />}
        {state === "fail" && <XCircle className="size-4 text-crit" />}
        {state === "unknown" && <CircleHelp className="size-4 text-dim" />}
        {state === "busy" && <Loader2 className="size-4 animate-spin text-accent" />}
      </span>
      <div className="min-w-0 flex-1">{children}</div>
    </div>
  );
}

function Bar({ value, tone = "accent" }: { value: number; tone?: "accent" | "ok" | "crit" }) {
  return (
    <div className="h-2 overflow-hidden rounded-full bg-raised">
      <div className={clsx("h-full rounded-full transition-all duration-500", tone === "ok" ? "bg-ok" : tone === "crit" ? "bg-crit" : "bg-accent")} style={{ width: `${Math.max(2, Math.min(100, value * 100))}%` }} />
    </div>
  );
}

function errorText(i18n: ReturnType<typeof useI18n>, e: { code: string; message: string }): string {
  const known = i18n.t.errors[e.code];
  return known ? `${known.title}${known.hint ? ` ${known.hint}` : ""}` : e.message;
}

/** How far a root job is. The flash itself (its last step) is most of the time: it gets 85 % of the bar. */
export function jobFraction(p: JobProgress | null): number {
  if (!p) return 0;
  if (p.state === "done") return 1;
  if (!p.total || !p.step) return 0;
  if (p.kind === "flash" && p.total > 1) {
    const prep = 0.15;
    return p.step < p.total ? (prep * (p.step - 1)) / (p.total - 1) : prep + (1 - prep) * (p.sub ?? 0);
  }
  return Math.max(0, (p.step - 1) / p.total + (p.sub ?? 0) / p.total);
}

/** A root job on this computer: its step, the flash's own phase, a log tail. */
function JobView({ job, labels }: { job: JobProgress; labels: string[] }) {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const now = useNow();
  const [all, setAll] = useState(false);
  const logRef = useRef<HTMLPreElement>(null);
  useEffect(() => {
    logRef.current?.scrollTo({ top: logRef.current.scrollHeight });
  }, [job.lines.length, all]);
  const elapsed = (job.ended_unix ?? now) - job.started_unix;
  const tone = job.state === "failed" ? "crit" : job.state === "done" ? "ok" : "accent";
  const label = job.step ? labels[job.step - 1] ?? job.label : t.wizard.job.starting;
  return (
    <Panel tone={job.state === "failed" ? "crit" : job.state === "done" ? "ok" : undefined}>
      <div className="mb-2 flex flex-wrap items-center gap-2">
        {job.state === "running" && <Loader2 className="size-4 animate-spin text-accent" />}
        {job.state === "done" && <CheckCircle2 className="size-4 text-ok" />}
        {job.state === "failed" && <XCircle className="size-4 text-crit" />}
        <span className="font-semibold">{t.wizard.job.states[job.state]}</span>
        {job.step > 0 && <span className="text-muted">{fill(t.wizard.job.step, { n: f.int(job.step), total: f.int(job.total), label })}</span>}
        <span className="ms-auto text-[12px] text-dim">{fill(t.wizard.job.elapsed, { time: f.duration(elapsed) })}</span>
      </div>
      <Bar value={jobFraction(job)} tone={tone} />
      {job.kind === "flash" && job.phase && job.state === "running" && <div className="mt-2 text-[12.5px] text-muted">{t.wizard.flashPhases[job.phase] ?? job.phase}</div>}
      {job.error && (
        <div className="mt-2 text-[12.5px] text-crit">
          {job.error === "auth.dismissed" ? t.wizard.job.authDismissed : job.error === "auth.denied" ? t.wizard.job.authDenied : <Mono>{job.error}</Mono>}
        </div>
      )}
      <div className="mt-2">
        <button className="text-[12px] text-muted hover:text-fg" onClick={() => setAll(!all)}>
          {all ? t.wizard.job.lessLog : t.wizard.job.moreLog}
        </button>
        <pre ref={logRef} dir="ltr" className={clsx("mt-1 overflow-auto rounded-lg border border-line bg-bg/70 p-2 font-mono text-[11px] leading-[1.55] text-muted", all ? "max-h-72" : "max-h-28")}>
          {(all ? job.lines : job.lines.slice(-8)).join("\n") || "…"}
        </pre>
      </div>
    </Panel>
  );
}

function useRootJob(id: string | null): [JobProgress | null, (j: JobProgress | null) => void] {
  const [job, setJob] = useState<JobProgress | null>(null);
  useEffect(() => {
    if (!id) return;
    let off: (() => void) | undefined;
    let gone = false;
    void api.rootJob(id).then((j) => !gone && j && setJob(j));
    void api.onRootJob((p) => p.id === id && setJob(p)).then((u) => (gone ? u() : (off = u)));
    return () => {
      gone = true;
      off?.();
    };
  }, [id]);
  return [job, setJob];
}

/** A copy that reports as `map-copy` progress (the software restore, the DEM). */
function useCopy(id: string | null): MapCopyProgress | null {
  const [p, setP] = useState<MapCopyProgress | null>(null);
  useEffect(() => {
    if (!id) return;
    let off: (() => void) | undefined;
    let gone = false;
    void api.onMapCopy((x) => x.id === id && setP(x)).then((u) => (gone ? u() : (off = u)));
    return () => {
      gone = true;
      off?.();
    };
  }, [id]);
  return p;
}

function CopyView({ p }: { p: MapCopyProgress }) {
  const { t, f } = useI18n();
  const frac = p.state === "done" ? 1 : p.bytes_total ? p.bytes / p.bytes_total : p.files_total ? p.files_done / p.files_total : 0;
  return (
    <Panel tone={p.state === "failed" ? "crit" : p.state === "done" ? "ok" : undefined}>
      <div className="mb-2 flex flex-wrap items-center gap-2">
        {p.state === "running" && <Loader2 className="size-4 animate-spin text-accent" />}
        {p.state === "done" && <CheckCircle2 className="size-4 text-ok" />}
        {p.state === "failed" && <XCircle className="size-4 text-crit" />}
        <span className="font-semibold">{p.state === "running" ? t.wizard.copyPhases[p.phase ?? ""] ?? p.phase : t.maps.copyStates[p.state]}</span>
        <span className="ms-auto text-[12px] text-dim">
          {p.bytes_total > 0 && `${f.bytes(p.bytes)} / ${f.bytes(p.bytes_total)}`}
          {p.rate_bps > 0 && p.state === "running" && ` · ${f.bytes(p.rate_bps)}/s`}
          {p.eta_s != null && p.state === "running" && p.eta_s > 0 && ` · ${f.duration(p.eta_s)}`}
          {p.files_total > 0 && p.phase === "verify" && ` · ${f.int(p.files_done)} / ${f.int(p.files_total)}`}
        </span>
      </div>
      <Bar value={frac} tone={p.state === "failed" ? "crit" : p.state === "done" ? "ok" : "accent"} />
      {p.meta && <Mono className="mt-2 block text-[12px]">{p.meta}</Mono>}
      {p.error && <CopyError e={p.error} />}
    </Panel>
  );
}

function CopyError({ e }: { e: string }) {
  const { t, fill } = useI18n();
  const [code, ...rest] = e.split(":");
  const text = t.wizard.copyErrors[code];
  return <div className="mt-2 text-[12.5px] text-crit">{text ? fill(text, { a: rest[0] ?? "", b: rest[1] ?? "", c: rest[2] ?? "" }) : <Mono>{e}</Mono>}</div>;
}

/** The board's one-time checklist, refreshed when its snapshot changes. */
function useChecklist(boardKey: string | null): [Setup | null, () => void, boolean] {
  const snapAt = useStore((s) => (boardKey ? s.boards[boardKey]?.snapshot?.at_unix : undefined));
  const [setup, setSetup] = useState<Setup | null>(null);
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    if (!boardKey) return;
    setBusy(true);
    void api
      .setupChecklist(boardKey)
      .then(setSetup)
      .catch(() => setSetup(null))
      .finally(() => setBusy(false));
  }, [boardKey]);
  useEffect(load, [load, snapAt]);
  return [setup, load, busy];
}

const item = (s: Setup | null, id: string): SetupItem | undefined => s?.items.find((i) => i.id === id);

function ItemLine({ it }: { it: SetupItem | undefined }) {
  const { t, f, fill } = useI18n();
  if (!it) return <Line state="busy">…</Line>;
  const text = t.setup.items[it.id] ?? { t: it.id, ok: "", bad: "" };
  const show = (k: string, v: unknown): string =>
    Array.isArray(v) ? v.join("، ") : v == null ? "—" : typeof v === "boolean" ? (v ? "✓" : "✗") : typeof v === "number" ? (k.endsWith("_s") ? f.duration(Math.abs(v)) : f.int(v)) : String(v);
  const params = Object.fromEntries(Object.entries(it.params as Record<string, unknown>).map(([k, v]) => [k, show(k, v)]));
  return (
    <Line state={it.state}>
      <div className="font-medium">{text.t}</div>
      <div className="text-[12px] text-muted">
        <BidiText text={fill(it.state === "ok" ? text.ok : text.bad, params)} />
      </div>
    </Line>
  );
}

/** The BASIR steps need the new board connected. */
function useBoardKey(w: WizardState): { key: string | null; connected: boolean; connecting: boolean } {
  const b = useStore((s) => (w.profile_id ? s.boards[w.profile_id] : undefined));
  return { key: w.profile_id, connected: !!b?.snapshot && b.state !== "lost" && b.state !== "error", connecting: b?.state === "connecting" || b?.state === "lost" };
}

function NeedBoard({ w }: { w: WizardState }) {
  const { t } = useI18n();
  const profiles = useStore((s) => s.profiles);
  const b = useStore((s) => (w.profile_id ? s.boards[w.profile_id] : undefined));
  const view = profiles.find((p) => p.profile.id === w.profile_id);
  return (
    <Panel tone="warn">
      <div className="flex flex-wrap items-center gap-3">
        <CircleAlert className="size-4 text-warn" />
        <span className="flex-1">{b?.state === "lost" || b?.state === "connecting" ? t.wizard.needBoard.reconnecting : t.wizard.needBoard.text}</span>
        {view && b?.state !== "connecting" && (
          <Button size="sm" icon={<Plug className="size-3.5" />} onClick={() => void connectProfile(view)}>
            {t.common.connect}
          </Button>
        )}
      </div>
    </Panel>
  );
}

// ─────────────────────────── 1. carrier ───────────────────────────

export function CarrierStep({ w, update, env, onOk, art }: StepProps) {
  const { t } = useI18n();
  useEffect(() => onOk(!!w.carrier), [w.carrier, onOk]);
  useEffect(() => art(null), [art]);
  return (
    <div className="space-y-4">
      <div className="grid grid-cols-1 gap-3 md:grid-cols-3">
        {env.carriers.map((c) => {
          const sel = w.carrier === c.carrier;
          const txt = t.wizard.carriers[c.carrier];
          return (
            <button
              key={c.carrier}
              onClick={() => update({ carrier: c.carrier })}
              aria-pressed={sel}
              className={clsx("flex flex-col overflow-hidden rounded-2xl border text-start transition-all", sel ? "border-accent bg-accent-soft shadow-lg ring-2 ring-accent/40" : "border-line bg-card hover:border-line-strong")}
            >
              <div className="h-40 bg-bg/40 p-2">
                <CarrierPicture carrier={c.carrier} selected={sel} />
              </div>
              <div className="space-y-1 p-3">
                <div className="flex items-center gap-2">
                  <span className="text-[14.5px] font-semibold">{txt?.name ?? c.carrier}</span>
                  {c.tested ? <Badge tone="ok">{t.wizard.tested}</Badge> : <Badge tone="warn">{t.wizard.untested}</Badge>}
                </div>
                <div className="text-[12.5px] text-muted">{txt && <BidiText text={txt.desc} />}</div>
                <div className="text-[11.5px] text-dim">
                  <Mono>{`${c.board_conf} · ${c.camera_port}`}</Mono>
                </div>
              </div>
            </button>
          );
        })}
      </div>
      <Panel tone="info"><BidiText text={t.wizard.carrier.module} /></Panel>
    </div>
  );
}

// ─────────────────────────── 2. the flash kit ───────────────────────────

function problemText(t: ReturnType<typeof useI18n>["t"], fill: ReturnType<typeof useI18n>["fill"], p: { code: string; detail: string }) {
  return fill(t.wizard.kit.problems[p.code] ?? p.code, { detail: p.detail });
}

export function KitStep({ w, update, env, carrier, onOk, art }: StepProps) {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const cid = (w.carrier ?? "seeed_a603") as CarrierId;
  const [kits, setKits] = useState<KitCheck[] | null>(null);
  const [srcDir, setSrcDir] = useState(w.archives_dir ?? env.archive_dirs[0] ?? "");
  const [destDir, setDestDir] = useState((w.data.kit_dest as string) ?? env.archive_dirs[0] ?? "");
  const [archives, setArchives] = useState<ArchiveSet | null>(null);
  const [plan, setPlan] = useState<PreparePlan | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [job] = useRootJob(w.kit_job);
  const [showPrep, setShowPrep] = useState(false);
  const find = useCallback(async () => {
    setBusy("find");
    try {
      const extra = [w.kit_dir, destDir ? `${destDir}/Linux_for_Tegra` : null].filter(Boolean) as string[];
      const k = await api.kitFind(extra, cid);
      setKits(k);
      if (!w.kit_dir) {
        const ready = k.find((x) => x.ready) ?? k[0];
        if (ready) update({ kit_dir: ready.path });
      }
      if (!k.some((x) => x.ready)) setShowPrep(true);
    } catch (e) {
      setErr(asError(e).message);
    } finally {
      setBusy(null);
    }
  }, [cid, destDir, update, w.kit_dir]);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => void find(), [cid]);
  useEffect(() => {
    if (job?.state === "done") void find();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [job?.state]);
  const sel = kits?.find((k) => k.path === w.kit_dir) ?? null;
  useEffect(() => onOk(!!sel?.ready && env.flash_supported), [sel, onOk, env.flash_supported]);
  const running = job?.state === "running";
  useEffect(() => art(<KitArt running={running || busy === "md5"} ready={!!sel?.ready} fraction={jobFraction(job)} />), [art, running, busy, sel?.ready, job]);
  const req = { archives_dir: srcDir, dest_dir: destDir, carrier: cid };
  const checkArchives = async () => {
    setBusy("md5");
    setErr(null);
    setPlan(null);
    try {
      setArchives(await api.kitArchives(srcDir, cid, true));
      update({ archives_dir: srcDir, data: { ...w.data, kit_dest: destDir } });
      setPlan(await api.kitPreparePlan(req));
    } catch (e) {
      setErr(errorText(i18n, asError(e)));
    } finally {
      setBusy(null);
    }
  };
  const start = async (terminal: boolean) => {
    setBusy("start");
    setErr(null);
    try {
      if (terminal) {
        await api.kitPrepareTerminal(req);
        useStore.getState().toast({ kind: "info", title: t.wizard.kit.inTerminal });
      } else {
        const id = await api.kitPrepareStart(req);
        update({ kit_job: id, kit_dir: `${destDir}/Linux_for_Tegra` });
      }
    } catch (e) {
      setErr(errorText(i18n, asError(e)));
    } finally {
      setBusy(null);
    }
  };
  if (!env.flash_supported) return <Panel tone="warn"><BidiText text={t.wizard.kit.unsupported} /></Panel>;
  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-[13px] font-semibold">{t.wizard.kit.found}</span>
        <Button size="sm" variant="ghost" busy={busy === "find"} icon={<RefreshCw className="size-3.5" />} onClick={() => void find()}>
          {t.wizard.recheck}
        </Button>
        <Button
          size="sm"
          variant="ghost"
          icon={<FolderOpen className="size-3.5" />}
          onClick={async () => {
            const p = await api.pickFolder(t.wizard.kit.pickKit);
            if (p) {
              const c = await api.kitCheck(p, cid);
              if (c) {
                setKits((k) => [c, ...(k ?? []).filter((x) => x.path !== c.path)]);
                update({ kit_dir: c.path });
              } else setErr(fill(t.wizard.kit.notKit, { path: p }));
            }
          }}
        >
          {t.wizard.kit.pickKit}
        </Button>
      </div>
      {kits && kits.length === 0 && <Panel><BidiText text={t.wizard.kit.none} /></Panel>}
      {kits?.map((k) => (
        <label key={k.path} className={clsx("flex cursor-pointer gap-3 rounded-xl border p-3", w.kit_dir === k.path ? "border-accent bg-accent-soft" : "border-line bg-card")}>
          <input type="radio" className="mt-1" checked={w.kit_dir === k.path} onChange={() => update({ kit_dir: k.path })} />
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <Mono className="font-semibold">{k.path}</Mono>
              {k.ready ? <Badge tone="ok">{t.wizard.kit.ready}</Badge> : <Badge tone="warn">{t.wizard.kit.notReady}</Badge>}
            </div>
            <div className="flex flex-wrap gap-1.5 text-[12px]">
              <Badge tone={k.release_ok ? "ok" : "warn"}>{`L4T ${k.kit.release ?? "?"}`}</Badge>
              <Badge tone={k.kit.rootfs_ownership_ok === false || !k.kit.rootfs_populated ? "crit" : "ok"}>{t.wizard.kit.rootfs}</Badge>
              <Badge tone={k.kit.binaries_applied ? "ok" : "warn"}>{t.wizard.kit.binaries}</Badge>
              {k.overlay && (
                <Badge tone={k.overlay.applied ? "ok" : "warn"}>
                  <BidiText text={fill(t.wizard.kit.overlay, { name: k.overlay.name, n: f.int(k.overlay.matched.length) })} />
                </Badge>
              )}
              <Badge tone={k.board_conf_present ? "ok" : "crit"}>{k.board_conf}</Badge>
            </div>
            {k.problems.length > 0 && (
              <ul className="list-disc ps-5 text-[12px] text-warn">
                {k.problems.map((p) => (
                  <li key={p.code}>
                    <BidiText text={problemText(t, fill, p)} />
                  </li>
                ))}
              </ul>
            )}
          </div>
        </label>
      ))}
      <div className="rounded-xl border border-line">
        <button className="flex w-full items-center gap-2 px-3.5 py-2.5 text-start text-[13.5px] font-semibold" onClick={() => setShowPrep(!showPrep)} aria-expanded={showPrep}>
          <HardDriveDownload className="size-4 text-accent" />
          {t.wizard.kit.prepare}
        </button>
        {showPrep && (
          <div className="space-y-3 border-t border-line p-3.5">
            <p className="text-[12.5px] text-muted">
              <BidiText text={fill(t.wizard.kit.prepareIntro, { carrier: t.wizard.carriers[cid]?.name ?? cid })} />
            </p>
            <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
              <Field label={t.wizard.kit.archivesDir}>
                <div className="flex gap-2">
                  <input className={clsx(inputCls, "mono")} dir="ltr" value={srcDir} onChange={(e) => setSrcDir(e.target.value)} />
                  <Button onClick={async () => setSrcDir((await api.pickFolder(t.wizard.kit.archivesDir, srcDir)) ?? srcDir)} icon={<FolderOpen className="size-4" />} />
                </div>
              </Field>
              <Field label={t.wizard.kit.destDir} hint={t.wizard.kit.destHint}>
                <div className="flex gap-2">
                  <input className={clsx(inputCls, "mono")} dir="ltr" value={destDir} onChange={(e) => setDestDir(e.target.value)} />
                  <Button onClick={async () => setDestDir((await api.pickFolder(t.wizard.kit.destDir, destDir)) ?? destDir)} icon={<FolderOpen className="size-4" />} />
                </div>
              </Field>
            </div>
            <Button busy={busy === "md5"} disabled={!srcDir || !destDir || running} onClick={() => void checkArchives()}>
              {t.wizard.kit.checkArchives}
            </Button>
            {archives && (
              <div className="space-y-0.5">
                {archives.archives.map((a) => (
                  <Line key={a.role} state={a.size == null ? (plan?.already[a.role === "bsp" ? 1 : a.role === "rootfs" ? 2 : 3] ? "ok" : "fail") : a.md5_ok === false ? "fail" : a.md5_ok ? "ok" : "unknown"}>
                    <Mono>{a.name}</Mono>
                    <span className="ms-2 text-[12px] text-dim">{a.size != null ? f.bytes(a.size) : t.wizard.kit.missing}</span>
                    {a.md5_ok && <span className="ms-2 text-[12px] text-ok">{t.wizard.kit.md5ok}</span>}
                    {a.md5_ok === false && <span className="ms-2 text-[12px] text-crit">{fill(t.wizard.kit.md5bad, { got: a.md5 ?? "", want: a.expected_md5 })}</span>}
                  </Line>
                ))}
              </div>
            )}
            {plan && (
              <Panel>
                {plan.resume && (
                  <div className="mb-2 text-[12.5px] text-info">
                    <BidiText text={fill(t.wizard.kit.resume, { path: plan.l4t_dir })} />
                  </div>
                )}
                <ol className="space-y-1">
                  {plan.steps.map((s, i) => (
                    <li key={s} className="flex items-center gap-2 text-[12.5px]">
                      <span className="flex size-5 items-center justify-center rounded-full bg-raised text-[11px] text-muted">{f.int(i + 1)}</span>
                      <BidiText className={plan.already[i] ? "text-dim line-through" : ""} text={t.wizard.kitSteps[i] ?? s} />
                      {plan.already[i] && <Badge tone="ok">{t.wizard.kit.alreadyDone}</Badge>}
                    </li>
                  ))}
                </ol>
                <div className="mt-2 text-[12px] text-muted">
                  <BidiText text={fill(t.wizard.kit.space, { need: f.bytes(plan.need_bytes), free: plan.free_bytes != null ? f.bytes(plan.free_bytes) : "?" })} />
                </div>
                <details className="mt-2 text-[12px]">
                  <summary className="cursor-pointer text-muted">{t.wizard.kit.commands}</summary>
                  <pre dir="ltr" className="mt-1 overflow-x-auto rounded-lg bg-bg/70 p-2 font-mono text-[11px] text-muted">{plan.commands.join("\n")}</pre>
                </details>
                <p className="mt-2 text-[12px] text-dim"><BidiText text={t.wizard.kit.rootNote} /></p>
                <div className="mt-3 flex flex-wrap gap-2">
                  {env.pkexec && (
                    <Button variant="primary" busy={busy === "start"} disabled={running} icon={<Play className="size-4" />} onClick={() => void start(false)}>
                      {t.wizard.kit.start}
                    </Button>
                  )}
                  <Button variant={env.pkexec ? "ghost" : "primary"} disabled={running} icon={<Terminal className="size-4" />} onClick={() => void start(true)}>
                    {t.wizard.kit.terminal}
                  </Button>
                </div>
              </Panel>
            )}
            {job && <JobView job={job} labels={t.wizard.kitSteps} />}
          </div>
        )}
      </div>
      {err && <Panel tone="crit"><Mono className="whitespace-pre-wrap">{err}</Mono></Panel>}
      {carrier && !carrier.tested && <Panel tone="warn"><BidiText text={t.wizard.kit.untestedCarrier} /></Panel>}
    </div>
  );
}

// ─────────────────────────── 3. recovery mode ───────────────────────────

export function RecoveryStep({ w, update, carrier, env, onOk, art }: StepProps) {
  const { t, fill } = useI18n();
  const cid = (w.carrier ?? "seeed_a603") as CarrierId;
  const [devices, setDevices] = useState<RecoveryDevice[] | null>(null);
  const [phase, setPhase] = useState(0);
  const nano = devices?.filter((d) => d.orin_nano_family) ?? [];
  const detected = nano.length === 1 && (devices?.length ?? 0) === 1;
  useEffect(() => {
    const poll = () => void api.recoveryDevices().then(setDevices).catch(() => setDevices([]));
    poll();
    const id = window.setInterval(poll, 1000);
    return () => window.clearInterval(id);
  }, []);
  useEffect(() => {
    if (detected) return;
    const id = window.setInterval(() => setPhase((p) => (p + 1) % 4), 2600);
    return () => window.clearInterval(id);
  }, [detected]);
  useEffect(() => {
    if (detected && (w.module !== nano[0].model || w.module_serial !== nano[0].serial)) update({ module: nano[0].model, module_serial: nano[0].serial });
  }, [detected, nano, update, w.module, w.module_serial]);
  useEffect(() => onOk(detected), [detected, onOk]);
  const usbId = detected ? `0955:${nano[0].product_id}` : undefined;
  useEffect(() => art(<RecoveryArt carrier={cid} phase={phase} detected={detected} usbId={usbId} />), [art, cid, phase, detected, usbId]);
  const steps = t.wizard.recovery.how[cid] ?? t.wizard.recovery.how.seeed_a603;
  const shown = detected ? steps.length - 1 : phase;
  return (
    <div className="space-y-4">
      <ol className="space-y-1.5">
        {steps.map((s, i) => (
          <li key={i} className={clsx("flex items-start gap-3 rounded-xl border px-3 py-2 transition-colors", i === shown ? "border-accent bg-accent-soft" : i < shown ? "border-line bg-card opacity-80" : "border-line bg-card opacity-60")}>
            <span className={clsx("mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-full text-[12px] font-bold", i < shown || detected ? "bg-ok text-card" : i === shown ? "bg-accent text-accent-fg" : "bg-raised text-muted")}>{i + 1}</span>
            <BidiText text={fill(s, { usb: carrier?.usb_port ?? "", pins: carrier?.recovery_pins ?? "", power: carrier?.power_input ?? "" })} className="text-[13.5px]" />
          </li>
        ))}
      </ol>
      {!env.flash_supported && <Panel tone="warn"><BidiText text={t.wizard.kit.unsupported} /></Panel>}
      {devices === null ? (
        <Line state="busy"><BidiText text={t.wizard.recovery.looking} /></Line>
      ) : devices.length === 0 ? (
        <Panel>
          <Line state="busy"><BidiText text={t.wizard.recovery.waiting} /></Line>
        </Panel>
      ) : (
        <Panel tone={detected ? "ok" : "warn"}>
          {devices.map((d) => (
            <Line key={d.bus_path} state={d.orin_nano_family ? "ok" : "fail"}>
              <div className="font-semibold">{d.model}</div>
              <div className="text-[12px] text-muted">
                <Mono>{`USB ${d.bus_path} · 0955:${d.product_id}${d.serial ? ` · ${d.serial}` : ""}`}</Mono>
              </div>
              {!d.orin_nano_family && <div className="text-[12px] text-crit"><BidiText text={t.wizard.recovery.notNano} /></div>}
            </Line>
          ))}
          {devices.length > 1 && <div className="mt-1 text-[12.5px] text-warn"><BidiText text={t.wizard.recovery.many} /></div>}
        </Panel>
      )}
    </div>
  );
}

// ─────────────────────────── 4. identity ───────────────────────────

const USER_RE = /^[a-z_][a-z0-9_-]{0,31}$/;
const HOST_RE = /^(?!-)[A-Za-z0-9-]{1,63}(?<!-)$/;
const IP_RE = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\/(\d{1,2})$/;

function ipValid(s: string): boolean {
  const m = IP_RE.exec(s.trim());
  if (!m) return false;
  const oct = m.slice(1, 5).map(Number);
  const prefix = Number(m[5]);
  return oct.every((o) => o >= 0 && o <= 255) && prefix >= 8 && prefix <= 32 && oct[0] !== 0 && oct[0] !== 127 && oct[3] !== 0 && oct[3] !== 255;
}

function weak(pw: string, user: string, host: string): boolean {
  const classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/].filter((r) => r.test(pw)).length;
  return pw.length < 8 || classes < 2 || ["nvidia", "jetson", "password", "12345678", "basir"].includes(pw.toLowerCase()) || pw.toLowerCase() === user.toLowerCase() || pw.toLowerCase() === host.toLowerCase();
}

export function IdentityStep({ w, update, onOk, art }: StepProps) {
  const { t, fill } = useI18n();
  const secret = useStore((s) => s.wizardSecret);
  const setSecret = useStore((s) => s.setWizardSecret);
  const [again, setAgain] = useState(secret);
  const [check, setCheck] = useState<AddrCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [ack, setAck] = useState(false);
  const userOk = USER_RE.test(w.user) && !["root", "nvidia", "admin", "sudo"].includes(w.user);
  const hostOk = HOST_RE.test(w.hostname) && !/^\d+$/.test(w.hostname);
  const ipOk = ipValid(w.ip_cidr);
  const pwOk = secret.length > 0 && secret === again;
  useEffect(() => {
    setCheck(null);
    setAck(false);
    if (!ipOk) return;
    const id = window.setTimeout(() => {
      setChecking(true);
      void api
        .checkAddr(w.ip_cidr)
        .then(setCheck)
        .catch(() => setCheck(null))
        .finally(() => setChecking(false));
    }, 700);
    return () => window.clearTimeout(id);
  }, [w.ip_cidr, ipOk]);
  const addrOk = !!check && (!check.in_use || ack);
  useEffect(() => onOk(userOk && hostOk && ipOk && pwOk && addrOk), [userOk, hostOk, ipOk, pwOk, addrOk, onOk]);
  useEffect(() => art(<IdentityArt hostname={w.hostname} ip={w.ip_cidr} user={w.user} />), [art, w.hostname, w.ip_cidr, w.user]);
  return (
    <div className="space-y-4">
      <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
        <Field label={t.flash.user} error={w.user && !userOk ? t.wizard.identity.badUser : null}>
          <input className={clsx(inputCls, "mono")} dir="ltr" value={w.user} onChange={(e) => update({ user: e.target.value.trim() })} />
        </Field>
        <Field label={t.flash.hostname} error={w.hostname && !hostOk ? t.wizard.identity.badHost : null} hint={t.wizard.identity.hostHint}>
          <input className={clsx(inputCls, "mono")} dir="ltr" value={w.hostname} onChange={(e) => update({ hostname: e.target.value.trim() })} />
        </Field>
        <Field label={t.flash.password} hint={secret && weak(secret, w.user, w.hostname) ? t.wizard.identity.weak : t.wizard.identity.pwHint}>
          <input className={clsx(inputCls, "mono")} dir="ltr" type="password" autoComplete="new-password" value={secret} onChange={(e) => setSecret(e.target.value)} />
        </Field>
        <Field label={t.wizard.identity.again} error={again && again !== secret ? t.wizard.identity.mismatch : null}>
          <input className={clsx(inputCls, "mono")} dir="ltr" type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </Field>
        <Field label={t.flash.ip} error={w.ip_cidr && !ipOk ? t.wizard.identity.badIp : null} hint={t.flash.ipHint}>
          <input className={clsx(inputCls, "mono")} dir="ltr" value={w.ip_cidr} onChange={(e) => update({ ip_cidr: e.target.value.trim() })} />
        </Field>
      </div>
      <Panel tone={!check ? undefined : check.in_use ? "warn" : check.reachable_subnet ? "ok" : "warn"}>
        {checking || (!check && ipOk) ? (
          <Line state="busy"><BidiText text={t.wizard.identity.checking} /></Line>
        ) : !check ? (
          <Line state="unknown"><BidiText text={t.wizard.identity.enterIp} /></Line>
        ) : (
          <>
            <Line state={check.in_use ? "warn" : "ok"}>
              {check.in_use ? (
                <BidiText text={fill(t.wizard.identity.inUse, { ip: check.ip, ports: check.open_ports.join(", ") || "—", who: check.known.join("، ") || check.ssh_banner || "—" })} />
              ) : (
                <BidiText text={fill(t.wizard.identity.free, { ip: check.ip })} />
              )}
            </Line>
            {!check.reachable_subnet && (
              <Line state="warn">
                <BidiText text={fill(t.wizard.identity.otherSubnet, { ip: w.ip_cidr })} />
              </Line>
            )}
            {check.in_use && (
              <label className="mt-1 flex items-center gap-2 text-[12.5px]">
                <input type="checkbox" checked={ack} onChange={(e) => setAck(e.target.checked)} />
                <BidiText text={t.wizard.identity.ack} />
              </label>
            )}
          </>
        )}
      </Panel>
      <p className="text-[12px] text-dim"><BidiText text={t.wizard.identity.memoryNote} /></p>
    </div>
  );
}

// ─────────────────────────── 5. flash ───────────────────────────

export function flashRequest(w: WizardState, carrier: CarrierInfo | null, password: string): FlashRequest {
  return {
    l4t_dir: w.kit_dir ?? "",
    board_conf: carrier?.board_conf ?? "jetson-orin-nano-devkit-super",
    storage: "nvme",
    user: w.user,
    password,
    hostname: w.hostname,
    ip_cidr: w.ip_cidr,
    gateway: null,
    iface: carrier?.iface ?? "enP8p1s0",
  };
}

export function FlashStep({ w, update, carrier, env, onOk, art }: StepProps) {
  const i18n = useI18n();
  const { t } = i18n;
  const secret = useStore((s) => s.wizardSecret);
  const setSecret = useStore((s) => s.setWizardSecret);
  const [plan, setPlan] = useState<FlashPlan | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [job] = useRootJob(w.flash_job);
  const cid = (w.carrier ?? "seeed_a603") as CarrierId;
  const req = useMemo(() => flashRequest(w, carrier, secret), [w, carrier, secret]);
  useEffect(() => {
    if (!secret || !w.kit_dir) return;
    setErr(null);
    void api
      .flashPlan(req)
      .then(setPlan)
      .catch((e) => setErr(errorText(i18n, asError(e))));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [req.l4t_dir, req.user, req.hostname, req.ip_cidr, !!secret]);
  useEffect(() => {
    if (job?.state === "done" && job.flash_ok && w.flash_ok !== true) update({ flash_ok: true });
    if (job?.state === "failed" && w.flash_ok !== false) update({ flash_ok: false });
  }, [job?.state, job?.flash_ok, update, w.flash_ok]);
  const ok = w.flash_ok === true && (!job || job.state === "done");
  useEffect(() => onOk(ok), [ok, onOk]);
  const running = job?.state === "running";
  useEffect(() => art(<FlashArt carrier={cid} fraction={ok ? 1 : jobFraction(job)} running={running} done={ok} failed={job?.state === "failed"} />), [art, cid, job, running, ok]);
  const start = async (terminal: boolean) => {
    setBusy(true);
    setErr(null);
    try {
      if (terminal) {
        await api.flashRun(req);
        useStore.getState().toast({ kind: "info", title: t.flash.started, body: t.flash.startedHint });
      } else {
        const id = await api.flashStart(req);
        update({ flash_job: id, flash_ok: null });
      }
    } catch (e) {
      setErr(errorText(i18n, asError(e)));
    } finally {
      setBusy(false);
    }
  };
  if (!env.flash_supported) return <Panel tone="warn"><BidiText text={t.wizard.kit.unsupported} /></Panel>;
  return (
    <div className="space-y-4">
      {!w.kit_dir && <Panel tone="warn"><BidiText text={t.wizard.flash.noKit} /></Panel>}
      {!secret && (
        <Panel tone="warn">
          <Field label={t.wizard.flash.passwordAgain} hint={t.wizard.identity.memoryNote}>
            <input className={clsx(inputCls, "mono")} dir="ltr" type="password" value={secret} onChange={(e) => setSecret(e.target.value)} />
          </Field>
        </Panel>
      )}
      {ok && !job && <Panel tone="ok"><BidiText text={t.wizard.flash.flashedBefore} /></Panel>}
      {plan && !running && job?.state !== "done" && (
        <Panel>
          <div className="mb-2 grid grid-cols-2 gap-x-6 gap-y-1 text-[12.5px] md:grid-cols-4">
            <div>
              <div className="text-dim">{t.flash.hostname}</div>
              <Mono>{plan.hostname}</Mono>
            </div>
            <div>
              <div className="text-dim">{t.flash.ip}</div>
              <Mono>{plan.ip}</Mono>
            </div>
            <div>
              <div className="text-dim">{t.flash.conf}</div>
              <Mono>{plan.board_conf}</Mono>
            </div>
            <div>
              <div className="text-dim">{t.flash.storage}</div>
              <Mono>{`NVMe (${plan.external_device})`}</Mono>
            </div>
          </div>
          {plan.warnings.map((x) => (
            <Line key={x.code} state={x.code === "no_camera_driver" || x.code === "no_gateway" ? "unknown" : "warn"}>
              <span className="text-[12.5px]">{t.wizard.flash.warnings[x.code] ?? t.flash.warnings[x.code] ?? x.message}</span>
            </Line>
          ))}
          <details className="mt-1 text-[12px]">
            <summary className="cursor-pointer text-muted">{t.wizard.flash.whatRuns}</summary>
            <ol className="mt-1 list-decimal ps-5 text-muted">
              {plan.steps.map((s, i) => (
                <li key={s}>{t.wizard.flashSteps[i] ?? s}</li>
              ))}
            </ol>
            <pre dir="ltr" className="mt-1 overflow-x-auto whitespace-pre-wrap rounded-lg bg-bg/70 p-2 font-mono text-[11px] text-muted">{plan.flash_command}</pre>
          </details>
          <p className="mt-2 text-[12px] text-dim"><BidiText text={t.wizard.flash.time} /></p>
          <div className="mt-3 flex flex-wrap gap-2">
            {env.pkexec && (
              <Button variant="primary" busy={busy} icon={<Usb className="size-4" />} onClick={() => void start(false)}>
                {job?.state === "failed" ? t.wizard.flash.again : t.wizard.flash.start}
              </Button>
            )}
            <Button variant={env.pkexec ? "ghost" : "primary"} icon={<Terminal className="size-4" />} onClick={() => void start(true)}>
              {t.wizard.kit.terminal}
            </Button>
          </div>
        </Panel>
      )}
      {job && <JobView job={job} labels={t.wizard.flashSteps} />}
      {running && <p className="text-[12px] text-warn"><BidiText text={t.wizard.flash.noCancel} /></p>}
      {err && (
        <Panel tone="crit">
          <Mono className="whitespace-pre-wrap">{err}</Mono>
        </Panel>
      )}
    </div>
  );
}

// ─────────────────────────── 6. first boot ───────────────────────────

export function FirstBootStep({ w, update, onOk, art }: StepProps) {
  const i18n = useI18n();
  const { t, fill } = i18n;
  const secret = useStore((s) => s.wizardSecret);
  const setSecret = useStore((s) => s.setWizardSecret);
  const profiles = useStore((s) => s.profiles);
  const loadProfiles = useStore((s) => s.loadProfiles);
  const board = useStore((s) => (w.profile_id ? s.boards[w.profile_id] : undefined));
  const [banner, setBanner] = useState<string | null>(null);
  const [phase, setPhase] = useState(0);
  const [err, setErr] = useState<string | null>(null);
  const [connecting, setConnecting] = useState(false);
  const cid = (w.carrier ?? "seeed_a603") as CarrierId;
  const ip = w.ip_cidr.split("/")[0];
  const connected = !!board?.snapshot && board.state !== "error";
  useEffect(() => {
    if (banner || connected) return;
    const poll = () => void api.sshReady(ip).then((b) => b && setBanner(b)).catch(() => undefined);
    poll();
    const id = window.setInterval(poll, 2500);
    return () => window.clearInterval(id);
  }, [ip, banner, connected]);
  useEffect(() => {
    if (banner || connected) return;
    const id = window.setInterval(() => setPhase((p) => (p + 1) % 3), 2600);
    return () => window.clearInterval(id);
  }, [banner, connected]);
  const connect = useCallback(async () => {
    if (!secret) return;
    setConnecting(true);
    setErr(null);
    try {
      let pid = w.profile_id;
      if (!pid || !profiles.some((p) => p.profile.id === pid)) {
        const p: Profile = { id: "", name: w.hostname, host: ip, port: 22, user: w.user, auth: "password", key_path: null, expected_serial: null, notes: "", created_unix: 0, last_serial: null, last_hostname: null, last_seen_unix: null };
        pid = (await api.saveProfile(p, secret)).id;
        update({ profile_id: pid });
        await loadProfiles();
      }
      const r = await useStore.getState().connect(pid, secret);
      if (r) {
        update({ board_serial: r.snapshot.report.identity?.serial ?? null, profile_id: r.board_key });
        useStore.getState().select(r.board_key);
      } else {
        const e = useStore.getState().boards[pid]?.error;
        setErr(e ? errorText(i18n, e) : t.wizard.firstboot.failed);
      }
    } catch (e) {
      setErr(errorText(i18n, asError(e)));
    } finally {
      setConnecting(false);
    }
  }, [secret, w.profile_id, w.hostname, w.user, profiles, ip, update, loadProfiles, i18n, t]);
  useEffect(() => {
    if (banner && !connected && !connecting && secret && !err) void connect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [banner]);
  useEffect(() => onOk(connected), [connected, onOk]);
  useEffect(() => art(<FirstBootArt carrier={cid} phase={banner ? 2 : phase} ready={connected} />), [art, cid, phase, banner, connected]);
  const how = t.wizard.firstboot.how;
  const shown = connected ? how.length : banner ? 3 : phase;
  const others = profiles.filter((p) => !p.demo || p.profile.id === w.profile_id);
  return (
    <div className="space-y-4">
      <ol className="space-y-1.5">
        {how.map((s, i) => (
          <li key={i} className={clsx("flex items-start gap-3 rounded-xl border px-3 py-2", i === shown ? "border-accent bg-accent-soft" : "border-line bg-card", i > shown && "opacity-60")}>
            <span className={clsx("mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-full text-[12px] font-bold", i < shown ? "bg-ok text-card" : i === shown ? "bg-accent text-accent-fg" : "bg-raised text-muted")}>{i + 1}</span>
            <BidiText text={fill(s, { ip, user: w.user })} className="text-[13.5px]" />
          </li>
        ))}
      </ol>
      <Panel tone={connected ? "ok" : banner ? "info" : undefined}>
        {connected ? (
          <Line state="ok">
            <BidiText text={fill(t.wizard.firstboot.connected, { host: board?.snapshot?.report.identity?.hostname ?? w.hostname, serial: board?.snapshot?.report.identity?.serial ?? "—" })} />
          </Line>
        ) : banner ? (
          <Line state={connecting ? "busy" : "ok"}>
            <BidiText text={fill(t.wizard.firstboot.answers, { ip })} /> <Mono className="text-[11.5px] text-dim">{banner}</Mono>
          </Line>
        ) : (
          <Line state="busy">
            <BidiText text={fill(t.wizard.firstboot.waiting, { ip })} />
          </Line>
        )}
        {!secret && !connected && (
          <div className="mt-2">
            <Field label={t.wizard.flash.passwordAgain}>
              <input className={clsx(inputCls, "mono")} dir="ltr" type="password" value={secret} onChange={(e) => setSecret(e.target.value)} />
            </Field>
          </div>
        )}
        {banner && !connected && (
          <Button className="mt-2" size="sm" busy={connecting} disabled={!secret} icon={<Plug className="size-3.5" />} onClick={() => void connect()}>
            {t.common.connect}
          </Button>
        )}
      </Panel>
      {err && <Panel tone="crit">{err}</Panel>}
      {!connected && others.length > 0 && (
        <details className="text-[12.5px]">
          <summary className="cursor-pointer text-muted">{t.wizard.firstboot.useSaved}</summary>
          <div className="mt-2 flex flex-wrap gap-2">
            {others.map((p) => (
              <Button
                key={p.profile.id}
                size="sm"
                onClick={() => {
                  update({ profile_id: p.profile.id });
                  void connectProfile(p);
                }}
              >
                {p.profile.name || p.profile.host}
              </Button>
            ))}
          </div>
        </details>
      )}
    </div>
  );
}

// ─────────────────────────── 7. preparing BASIR ───────────────────────────

export function CameraDriverStep({ w, setData, onOk, art }: StepProps) {
  const { t, fill } = useI18n();
  const { key, connected } = useBoardKey(w);
  const [setup, load] = useChecklist(connected ? key : null);
  const requestAction = useStore((s) => s.requestAction);
  const it = item(setup, "camera_driver");
  // the sensor (the driver) and the software that reads it (NVIDIA's GStreamer plugins)
  const [camSw, setCamSw] = useState(false);
  const driverOk = it?.state === "ok";
  const ok = driverOk && camSw;
  const rebootAt = w.data.camdrv_reboot as number | undefined;
  const now = useNow(5000);
  const rebooting = !!rebootAt && !ok && now - rebootAt < 600;
  useEffect(() => {
    if (!rebooting) return;
    const id = window.setInterval(load, 5000);
    return () => window.clearInterval(id);
  }, [rebooting, load]);
  useEffect(() => onOk(ok), [ok, onOk]);
  useEffect(() => art(<CameraDriverArt state={ok ? "ok" : rebooting || !connected ? "rebooting" : "idle"} />), [art, ok, rebooting, connected]);
  if (!connected && !rebooting) return <NeedBoard w={w} />;
  return (
    <div className="space-y-4">
      <Panel tone={driverOk ? "ok" : undefined}>
        <ItemLine it={it} />
      </Panel>
      {!driverOk && (
        <Panel>
          <p className="text-[13px]">{fill(t.wizard.camdrv.intro, { carrier: t.wizard.carriers[w.carrier ?? "seeed_a603"]?.name ?? "" })}</p>
          <ul className="mt-2 list-disc space-y-0.5 ps-5 text-[12.5px] text-muted">
            {t.wizard.camdrv.what.map((x) => (
              <li key={x}>
                <BidiText text={x} />
              </li>
            ))}
          </ul>
          <Button
            className="mt-3"
            variant="primary"
            disabled={!connected || rebooting}
            icon={<HardDriveDownload className="size-4" />}
            onClick={() => key && w.carrier && requestAction(key, { kind: "install_camera_driver", carrier: w.carrier as CarrierId }, () => setData("camdrv_reboot", Date.now() / 1000))}
          >
            {t.wizard.camdrv.install}
          </Button>
        </Panel>
      )}
      {rebooting && (
        <Panel tone="info">
          <Line state="busy">{connected ? t.wizard.camdrv.checking : t.wizard.camdrv.rebooting}</Line>
        </Panel>
      )}
      {connected && key && !rebooting && <CameraSoftwarePanel boardKey={key} onState={setCamSw} />}
    </div>
  );
}

export function SoftwareStep({ w, setData, onOk, art }: StepProps) {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const { key, connected } = useBoardKey(w);
  const [setup, load] = useChecklist(connected ? key : null);
  const [paths] = usePaths(connected ? key : null);
  // after the restore: the chosen commit (main's tip by default) built on the board and running
  const [code, setCode] = useState<{ ok: boolean; done: boolean; commit: string | null }>({ ok: false, done: false, commit: null });
  const onCode = useCallback((s: { ok: boolean; done: boolean; commit: string | null }) => setCode(s), []);
  const profiles = useStore((s) => s.profiles);
  const [source, setSource] = useState<"archive" | "board">((w.data.software_source as "archive" | "board") ?? "archive");
  const [archives, setArchives] = useState<LocalArchive[] | null>(null);
  const [path, setPath] = useState<string>((w.data.software_archive as string) ?? "");
  const [plan, setPlan] = useState<ArchivePlan | null>(null);
  const [pw, setPw] = useState("");
  const [useLogin, setUseLogin] = useState(true);
  const [copyId, setCopyId] = useState<string | null>(null);
  const [dlg, setDlg] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const p = useCopy(copyId);
  const it = item(setup, "basir");
  const restored = it?.state === "ok";
  const ok = restored && code.ok;
  const loginPw = !!profiles.find((x) => x.profile.id === key && (x.has_password || x.profile.auth === "password"));
  useEffect(() => {
    void api.localArchives([]).then((a) => {
      setArchives(a);
      if (!path && a[0]) setPath(a[0].path);
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (!path || !key || !connected || source !== "archive") return;
    setPlan(null);
    setErr(null);
    void api
      .archivePlan(key, path)
      .then(setPlan)
      .catch((e) => setErr(errorText(i18n, asError(e))));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [path, key, connected, source]);
  useEffect(() => {
    if (p?.state === "done") load();
  }, [p?.state, load]);
  useEffect(() => onOk(ok), [ok, onOk]);
  const running = p?.state === "running";
  const frac = p ? (p.bytes_total ? p.bytes / p.bytes_total : 0) : 0;
  useEffect(() => art(<SoftwareArt running={running} fraction={frac} done={ok} />), [art, running, frac, ok]);
  if (!connected) return <NeedBoard w={w} />;
  const start = async () => {
    if (!plan) return;
    setBusy(true);
    setErr(null);
    try {
      setCopyId(await api.startArchiveCopy(plan, pw || null, useLogin && loginPw && !pw));
      setData("software_archive", path);
    } catch (e) {
      setErr(errorText(i18n, asError(e)));
    } finally {
      setBusy(false);
    }
  };
  const noSpace = plan && plan.free != null && plan.need > plan.free;
  return (
    <div className="space-y-4">
      <Panel tone={restored ? "ok" : undefined}>
        <ItemLine it={it} />
      </Panel>
      {restored && key && (
        <>
          <RestartLoopBanner view={paths} />
          <BuildPanel boardKey={key} data={w.data} setData={setData} onState={onCode} />
          <OwnersPanel boardKey={key} />
          {code.ok && <CleanupPanel boardKey={key} />}
        </>
      )}
      {!restored && (
        <>
          <Segmented
            value={source}
            onChange={(v) => {
              setSource(v);
              setData("software_source", v);
            }}
            options={[
              { value: "archive", label: t.wizard.software.fromArchive },
              { value: "board", label: t.wizard.software.fromBoard },
            ]}
          />
          {source === "archive" ? (
            <div className="space-y-3">
              <div className="space-y-1.5">
                {archives?.length === 0 && <Panel tone="warn"><BidiText text={t.wizard.software.noArchive} /></Panel>}
                {archives?.map((a) => (
                  <label key={a.path} className={clsx("flex cursor-pointer items-start gap-3 rounded-xl border p-3", path === a.path ? "border-accent bg-accent-soft" : "border-line bg-card")}>
                    <input type="radio" className="mt-1" checked={path === a.path} onChange={() => setPath(a.path)} />
                    <div className="min-w-0">
                      <Mono className="font-semibold">{a.name}</Mono>
                      <div className="text-[12px] text-muted">
                        {f.bytes(a.size)} · {f.date(a.mtime_unix)}
                        {a.commit && ` · ${a.commit}`}
                      </div>
                      <div className="text-[11.5px]">{a.expected_md5 ? <span className="text-ok">{fill(t.wizard.software.md5known, { md5: a.expected_md5.slice(0, 12) })}</span> : <span className="text-warn">{t.wizard.software.md5unknown}</span>}</div>
                    </div>
                  </label>
                ))}
                <Button
                  size="sm"
                  variant="ghost"
                  icon={<FolderOpen className="size-3.5" />}
                  onClick={async () => {
                    const x = await api.pickFile(t.wizard.software.pick, ["zst"]);
                    if (x) {
                      setPath(x);
                      const more = await api.localArchives([x]);
                      setArchives((old) => [...(old ?? []), ...more.filter((m) => !(old ?? []).some((o) => o.path === m.path))]);
                    }
                  }}
                >
                  {t.wizard.software.pick}
                </Button>
              </div>
              {plan && !p && (
                <Panel>
                  <div className="grid grid-cols-1 gap-1 text-[12.5px] md:grid-cols-2">
                    <div>
                      <span className="text-dim">{t.wizard.software.to}: </span>
                      <Mono>{plan.remote_path}</Mono>
                    </div>
                    <div className={noSpace ? "text-crit" : ""}>
                      <span className="text-dim">{t.wizard.software.space}: </span>
                      {fill(t.wizard.software.spaceVal, { need: f.bytes(plan.need), free: plan.free != null ? f.bytes(plan.free) : "?" })}
                    </div>
                  </div>
                  <ol className="mt-2 list-decimal space-y-0.5 ps-5 text-[12.5px] text-muted">
                    {t.wizard.software.steps.map((s) => (
                      <li key={s}>
                        <BidiText text={s} />
                      </li>
                    ))}
                  </ol>
                  <details className="mt-2 text-[12px]">
                    <summary className="cursor-pointer text-muted">{t.wizard.kit.commands}</summary>
                    <pre dir="ltr" className="mt-1 overflow-x-auto whitespace-pre-wrap rounded-lg bg-bg/70 p-2 font-mono text-[11px] text-muted">{plan.commands.join("\n")}</pre>
                  </details>
                  <div className="mt-3 rounded-lg border border-line bg-raised/50 p-3">
                    <div className="mb-1.5 text-[12.5px] font-medium">{t.actions.sudo}</div>
                    {loginPw && (
                      <label className="mb-2 flex items-center gap-2 text-[12.5px] text-muted">
                        <input type="checkbox" checked={useLogin} onChange={(e) => setUseLogin(e.target.checked)} />
                        {t.actions.useLogin}
                      </label>
                    )}
                    {(!loginPw || !useLogin) && <input className={clsx(inputCls, "mono")} dir="ltr" type="password" value={pw} onChange={(e) => setPw(e.target.value)} placeholder="sudo" />}
                  </div>
                  <Button className="mt-3" variant="primary" busy={busy} disabled={!!noSpace || (!pw && !(useLogin && loginPw))} icon={<Copy className="size-4" />} onClick={() => void start()}>
                    {t.wizard.software.start}
                  </Button>
                </Panel>
              )}
              {p && <CopyView p={p} />}
              {p?.state === "failed" && (
                <Button size="sm" icon={<RefreshCw className="size-3.5" />} onClick={() => setCopyId(null)}>
                  {t.wizard.software.again}
                </Button>
              )}
            </div>
          ) : (
            <Panel>
              <p className="text-[12.5px] text-muted">{t.setup.copyIntro}</p>
              <Button className="mt-2" icon={<Copy className="size-4" />} onClick={() => setDlg(true)}>
                {t.setup.copySoftware}
              </Button>
              {key && <SoftwareCopyDialog open={dlg} to={key} onClose={() => (setDlg(false), load())} />}
            </Panel>
          )}
        </>
      )}
      {err && <Panel tone="crit">{err}</Panel>}
      <p className="text-[12px] text-dim">{t.setup.calibNote}</p>
    </div>
  );
}

const SERVICE_ITEMS = ["services", "uart_setup", "power", "clock"];

export function ServicesStep({ w, onOk, art }: StepProps) {
  const { t } = useI18n();
  const { key, connected } = useBoardKey(w);
  const [setup, load] = useChecklist(connected ? key : null);
  const requestAction = useStore((s) => s.requestAction);
  const items = SERVICE_ITEMS.map((id) => item(setup, id));
  const ok = items.every((i) => i?.state === "ok");
  const next = items.find((i) => i && i.state !== "ok" && i.fix?.kind === "action");
  useEffect(() => onOk(ok), [ok, onOk]);
  useEffect(() => art(<ServicesArt ok={item(setup, "power")?.state === "ok"} />), [art, setup]);
  const [paths] = usePaths(connected ? key : null);
  if (!connected) return <NeedBoard w={w} />;
  return (
    <div className="space-y-4">
      <RestartLoopBanner view={paths} />
      <Panel>
        <div className="divide-y divide-line">
          {items.map((it, i) => (
            <div key={SERVICE_ITEMS[i]} className="flex items-center gap-3 py-1.5">
              <div className="min-w-0 flex-1">
                <ItemLine it={it} />
              </div>
              {it?.fix?.kind === "action" && it.state !== "ok" && (
                <Button size="sm" onClick={() => it.fix?.kind === "action" && key && requestAction(key, it.fix.action, load)}>
                  {t.setup.fix}
                </Button>
              )}
              {it?.fix?.kind === "software" && it.state !== "ok" && <span className="text-[12px] text-dim">{t.wizard.services.needSoftware}</span>}
            </div>
          ))}
        </div>
      </Panel>
      {next && next.fix?.kind === "action" && (
        <Button variant="primary" icon={<Play className="size-4" />} onClick={() => next.fix?.kind === "action" && key && requestAction(key, next.fix.action, load)}>
          {t.wizard.services.next}
        </Button>
      )}
      <p className="text-[12px] text-dim"><BidiText text={t.wizard.services.note} /></p>
    </div>
  );
}

export function ConfigStep({ w, setData, onOk, art }: StepProps) {
  const { t } = useI18n();
  const { key, connected } = useBoardKey(w);
  const snap = useStore((s) => (key ? s.boards[key]?.snapshot : undefined));
  const [summary, setSummary] = useState<ConfigSummary | null>(null);
  const path = snap?.active?.config_real ?? null;
  const confirmed = w.data.config_confirmed === path && !!path;
  useEffect(() => {
    if (!key || !path) return;
    void api
      .readConfig(key, path)
      .then(setSummary)
      .catch(() => setSummary((snap?.report.builds?.builds ?? []).flatMap((b) => b.configs).find((c) => c.path === path) ?? null));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, path]);
  useEffect(() => onOk(confirmed), [confirmed, onOk]);
  useEffect(() => art(<ConfigArt />), [art]);
  if (!connected) return <NeedBoard w={w} />;
  if (!path) return <Panel tone="warn"><BidiText text={t.wizard.config.noConfig} /></Panel>;
  return (
    <div className="space-y-4">
      <Panel tone="info">
        <BidiText text={t.wizard.config.intro} />
        <div className="mt-1">
          <Mono>{path}</Mono>
        </div>
      </Panel>
      {summary && key && <ConfigSettingsForm boardKey={key} summary={summary} />}
      <label className="flex items-center gap-2 rounded-xl border border-line bg-card px-3 py-2.5 text-[13px]">
        <input type="checkbox" checked={confirmed} onChange={(e) => setData("config_confirmed", e.target.checked ? path : null)} />
        <BidiText text={t.wizard.config.confirm} />
      </label>
    </div>
  );
}

export function DemStep({ w, setData, env, onOk, art }: StepProps) {
  const i18n = useI18n();
  const { t, fill } = i18n;
  const { key, connected } = useBoardKey(w);
  const [setup, load] = useChecklist(connected ? key : null);
  const snap = useStore((s) => (key ? s.boards[key]?.snapshot : undefined));
  const requestAction = useStore((s) => s.requestAction);
  const [local, setLocal] = useState<string>((w.data.dem_local as string) ?? env.dems[0] ?? "");
  const [copy, setCopy] = useState<{ id: string; path: string } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const p = useCopy(copy?.id ?? null);
  const it = item(setup, "maps");
  // the DEM the active config reads (not just any DEM on the board)
  const [paths, reloadPaths] = usePaths(connected ? key : null);
  const demOk = paths?.dem ? paths.dem.exists : (it?.params as Record<string, unknown> | undefined)?.dem === true;
  useEffect(() => {
    if (p?.state === "done") {
      load();
      reloadPaths();
    }
  }, [p?.state, load, reloadPaths]);
  useEffect(() => onOk(demOk), [demOk, onOk]);
  useEffect(() => art(<DemArt running={p?.state === "running"} done={demOk} />), [art, p?.state, demOk]);
  if (!connected) return <NeedBoard w={w} />;
  const cfg = snap?.active?.config_real ?? null;
  const start = async () => {
    if (!key || !local) return;
    setErr(null);
    try {
      setCopy(await api.startDemCopy(key, local));
      setData("dem_local", local);
    } catch (e) {
      setErr(errorText(i18n, asError(e)));
    }
  };
  return (
    <div className="space-y-4">
      <RestartLoopBanner view={paths} />
      <Panel tone={demOk ? "ok" : undefined}>
        <Line state={demOk ? "ok" : it ? "fail" : "busy"}>{demOk ? t.wizard.dem.ok : t.wizard.dem.missing}</Line>
      </Panel>
      {key && <PathPanel boardKey={key} which="dem" view={paths} reload={reloadPaths} />}
      {!demOk && (
        <Panel>
          <Field label={t.wizard.dem.file}>
            <div className="flex gap-2">
              <input className={clsx(inputCls, "mono")} dir="ltr" value={local} onChange={(e) => setLocal(e.target.value)} />
              <Button icon={<FolderOpen className="size-4" />} onClick={async () => setLocal((await api.pickFile(t.wizard.dem.file, ["tif", "tiff"])) ?? local)} />
            </div>
          </Field>
          <p className="mt-2 text-[12px] text-dim"><BidiText text={t.wizard.dem.how} /></p>
          <Button className="mt-3" variant="primary" disabled={!local || p?.state === "running"} icon={<Copy className="size-4" />} onClick={() => void start()}>
            {t.wizard.dem.copy}
          </Button>
        </Panel>
      )}
      {p && <CopyView p={p} />}
      {p?.state === "done" && copy && cfg && !demOk && (
        <Panel tone="info">
          <BidiText text={fill(t.wizard.dem.setConfig, { path: copy.path })} />
          <Button
            className="mt-2"
            size="sm"
            variant="primary"
            onClick={() => key && requestAction(key, { kind: "set_config_values", config: cfg, changes: [{ key: "map.dem_path", value: copy.path }] }, load)}
          >
            {t.wizard.dem.useIt}
          </Button>
        </Panel>
      )}
      {err && <Panel tone="crit">{err}</Panel>}
    </div>
  );
}

function PageStep({ w, onOk, art, id, page, node }: StepProps & { id: "maps" | "calibration"; page: "map" | "camera"; node: (ok: boolean) => ReactNode }) {
  const { t } = useI18n();
  const { key, connected } = useBoardKey(w);
  const [setup, load, busy] = useChecklist(connected ? key : null);
  const it = item(setup, id);
  const [paths, reloadPaths] = usePaths(connected && page === "map" ? key : null);
  // maps: the tile folder the active config reads, checked as BASIR reads it; camera: a real frame
  const [extra, setExtra] = useState(false);
  const ok = it?.state === "ok" && extra;
  useEffect(() => onOk(ok), [ok, onOk]);
  useEffect(() => art(node(ok)), [art, ok, node]);
  if (!connected) return <NeedBoard w={w} />;
  const go = () => {
    const st = useStore.getState();
    if (key) st.select(key);
    st.go(page);
    st.minimizeWizard();
  };
  const txt = page === "map" ? t.wizard.maps : t.wizard.camera;
  return (
    <div className="space-y-4">
      {page === "map" && <RestartLoopBanner view={paths} />}
      <Panel tone={it?.state === "ok" ? "ok" : undefined}>
        <ItemLine it={it} />
      </Panel>
      {key && page === "map" && <PathPanel boardKey={key} which="maps" view={paths} reload={reloadPaths} onState={setExtra} />}
      {key && page === "camera" && <CaptureTest boardKey={key} onState={setExtra} />}
      <Panel>
        <ol className="list-decimal space-y-1 ps-5 text-[13px]">
          {txt.how.map((x) => (
            <li key={x}>
              <BidiText text={x} />
            </li>
          ))}
        </ol>
        <div className="mt-3 flex flex-wrap gap-2">
          <Button variant="primary" icon={<ExternalLink className="size-4" />} onClick={go}>
            {txt.go}
          </Button>
          <Button busy={busy} icon={<RefreshCw className="size-4" />} onClick={load}>
            {t.wizard.recheck}
          </Button>
        </div>
      </Panel>
    </div>
  );
}

export function MapsStep(props: StepProps) {
  const node = useCallback((ok: boolean) => <MapsArt done={ok} />, []);
  return <PageStep {...props} id="maps" page="map" node={node} />;
}

export function CameraStep(props: StepProps) {
  const node = useCallback((ok: boolean) => <CameraArt done={ok} />, []);
  return <PageStep {...props} id="calibration" page="camera" node={node} />;
}

// ─────────────────────────── 8. summary ───────────────────────────

export function SummaryStep({ w, update, setData, onOk, art, stepTitle }: StepProps & { stepTitle: (id: string) => string }) {
  const { t } = useI18n();
  const { key, connected } = useBoardKey(w);
  const [setup] = useChecklist(connected ? key : null);
  // the board is marked ready only when the final check is all green (or the operator confirms by hand)
  const onReady = useCallback(
    (ready: boolean) => {
      onOk(ready);
      if (w.data.ready !== ready) setData("ready", ready);
    },
    [onOk, setData, w.data.ready],
  );
  useEffect(() => {
    if (!connected) onOk(false);
  }, [connected, onOk]);
  useEffect(() => art(<SummaryArt done={setup?.done ?? 0} total={setup?.items.length ?? 10} />), [art, setup]);
  const left = setup?.items.filter((i) => i.state !== "ok") ?? [];
  return (
    <div className="space-y-4">
      {!connected && <NeedBoard w={w} />}
      {connected && key && (
        <FinalReadiness boardKey={key} expect={(w.data.build_commit as string) ?? null} goStep={(step) => update({ step })} onState={onReady} />
      )}
      {setup && (
        <Panel tone={left.length === 0 ? "ok" : undefined}>
          <div className="mb-1 font-semibold">{left.length === 0 ? t.wizard.summary.allGreen : t.wizard.summary.checklist}</div>
          <div className="grid grid-cols-1 gap-x-6 md:grid-cols-2">
            {setup.items.map((it) => (
              <ItemLine key={it.id} it={it} />
            ))}
          </div>
        </Panel>
      )}
      {(left.length > 0 || w.skipped.length > 0) && (
        <Panel tone="warn">
          <div className="mb-1 font-semibold">{t.wizard.summary.left}</div>
          <ul className="list-disc space-y-0.5 ps-5 text-[12.5px]">
            {w.skipped.map((s) => (
              <li key={s}>{`${stepTitle(s)} — ${t.wizard.summary.skipped}`}</li>
            ))}
            {left.map((i) => (
              <li key={i.id}>{t.setup.items[i.id]?.t ?? i.id}</li>
            ))}
          </ul>
        </Panel>
      )}
      <p className="text-[12px] text-dim"><BidiText text={t.wizard.summary.note} /></p>
    </div>
  );
}
