// The new-board wizard's automatic set-up panels: the camera's GStreamer plugins, a real capture, BASIR's latest
// code built on the board and switched to (with the rollback), the folders and copies a restore left behind, the
// active config's map and DEM paths with BASIR's restart loop, and the final readiness check. Each one reads the
// board, shows a plan, runs it after one confirmation and checks the result.

import clsx from "clsx";
import { Camera, CheckCircle2, CircleHelp, Cloud, FolderOpen, Hammer, Loader2, Play, RefreshCw, RotateCcw, ShieldCheck, Trash2, TriangleAlert, Undo2, UserCheck, XCircle } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n";
import { provisionDict, type ProvisionDict } from "../../i18n/provision";
import { api, asError } from "../../lib/api";
import { prov } from "../../lib/provisionApi";
import type { BoardJob, BuildPlan, CameraPlan, CameraSoftware, Capture, CleanupOutcome, CleanupPlan, FinalCheck, NotOwned, PathsView, ProvNote, ReadyItem, RepoInfo, SwitchPlan, ToolFile } from "../../lib/provisionTypes";
import { useStore } from "../../lib/store";
import type { DiffLine, MapCopy } from "../../lib/types";
import { Badge, BidiText, Button, Field, inputCls, Mono } from "../ui";

// ─────────────────────────── shared pieces ───────────────────────────

export function useProv() {
  const i18n = useI18n();
  const p = useMemo(() => provisionDict(i18n.lang), [i18n.lang]);
  return { ...i18n, p };
}

type State = "ok" | "warn" | "fail" | "unknown" | "busy";

function Box({ children, tone, className }: { children: ReactNode; tone?: "ok" | "warn" | "crit" | "info"; className?: string }) {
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

function Row({ state, children }: { state: State; children: ReactNode }) {
  return (
    <div className="flex items-start gap-2 py-1">
      <span className="mt-0.5 shrink-0">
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

function Title({ icon, children }: { icon: ReactNode; children: ReactNode }) {
  return (
    <div className="mb-2 flex items-center gap-2 text-[14px] font-semibold">
      <span className="text-accent">{icon}</span>
      {children}
    </div>
  );
}

function Diff({ lines }: { lines: DiffLine[] }) {
  return (
    <div className="mt-1.5 max-h-56 overflow-auto rounded-md border border-line bg-bg/60 py-1 font-mono text-[11.5px] leading-[1.6]" dir="ltr">
      {lines.map((d, i) =>
        d.op === "~" ? (
          <div key={i} className="px-2 text-dim">
            ⋯
          </div>
        ) : (
          <div key={i} className={clsx("flex gap-2 whitespace-pre px-2", d.op === "+" && "bg-ok-soft text-ok", d.op === "-" && "bg-crit-soft text-crit")}>
            <span className="w-8 shrink-0 select-none text-end text-dim">{d.new ?? d.old ?? ""}</span>
            <span className="w-3 shrink-0 select-none">{d.op === " " ? "" : d.op}</span>
            <span>{d.text}</span>
          </div>
        ),
      )}
    </div>
  );
}

function Commands({ lines }: { lines: string[] }) {
  const { p } = useProv();
  if (!lines.length) return null;
  return (
    <details className="mt-2 text-[12px]">
      <summary className="cursor-pointer text-muted">{p.common.commands}</summary>
      <pre dir="ltr" className="mt-1 overflow-x-auto whitespace-pre-wrap rounded-lg bg-bg/70 p-2 font-mono text-[11px] text-muted">{lines.join("\n")}</pre>
    </details>
  );
}

/** A list in the window's language ("a، b" or "a, b"). */
function joinList(lang: string, v: string[]): string {
  return v.join(lang === "fa" ? "، " : ", ");
}

function fmtParam(v: unknown, f: ReturnType<typeof useI18n>["f"], key: string, lang = "fa"): string {
  if (v == null) return "—";
  if (Array.isArray(v)) return joinList(lang, v.map((x) => fmtParam(x, f, key, lang)));
  if (typeof v === "number") return key.endsWith("_s") ? f.skew(v) : key === "free" || key === "need" ? f.bytes(v) : f.int(v);
  if (typeof v === "boolean") return v ? "✓" : "✗";
  if (typeof v === "object") return joinList(lang, Object.entries(v as Record<string, unknown>).map(([k, x]) => `${k} ${x ? "✓" : "✗"}`));
  return String(v);
}

export function noteText(p: ProvisionDict, n: ProvNote, f: ReturnType<typeof useI18n>["f"], fill: ReturnType<typeof useI18n>["fill"], lang = "fa"): string {
  const params = Object.fromEntries(Object.entries(n.params).map(([k, v]) => [k, fmtParam(v, f, k, lang)]));
  return fill(p.notes[n.code] ?? n.code, params);
}

/** An error from a set-up command in the window's language. */
export function provError(i18n: ReturnType<typeof useProv>, e: unknown): string {
  const err = asError(e);
  const own = i18n.p.errors[err.code];
  if (own) {
    // a coded error's message is `a:b:c`; a job's error is `code:a:b`
    const rest = err.message.startsWith(`${err.code}:`) ? err.message.slice(err.code.length + 1) : err.message;
    const [a, b, c] = rest.split(":");
    return i18n.fill(own, { a: a ?? "", b: b ?? "", c: c ?? "" });
  }
  const known = i18n.t.errors[err.code];
  return known ? `${known.title}${known.hint ? ` ${known.hint}` : ""}` : err.message;
}

function jobError(i18n: ReturnType<typeof useProv>, e: string): string {
  const [code, ...rest] = e.split(":");
  const own = i18n.p.errors[code];
  return own ? i18n.fill(own, { a: rest[0] ?? "", b: rest[1] ?? "", c: rest[2] ?? "" }) : e;
}

/** A board job followed by its events (and its last state, for a panel that opens later). */
export function useBoardJob(id: string | null): BoardJob | null {
  const [job, setJob] = useState<BoardJob | null>(null);
  useEffect(() => {
    setJob(null);
    if (!id) return;
    let off: (() => void) | undefined;
    let gone = false;
    void prov().then(async (b) => {
      const j = await b.job(id);
      if (!gone && j) setJob(j);
      const u = await b.onJob((x) => x.id === id && setJob(x));
      if (gone) u();
      else off = u;
    });
    return () => {
      gone = true;
      off?.();
    };
  }, [id]);
  return job;
}

function fraction(j: BoardJob): number {
  if (j.state === "done") return 1;
  if (!j.total || !j.step) return 0;
  return Math.max(0, (j.step - 1) / j.total + (j.sub ?? 0) / j.total);
}

export function JobPanel({ job }: { job: BoardJob }) {
  const i18n = useProv();
  const { t, p, f, fill } = i18n;
  const [now, setNow] = useState(Date.now() / 1000);
  const [all, setAll] = useState(false);
  const ref = useRef<HTMLPreElement>(null);
  useEffect(() => {
    if (job.state !== "running") return;
    const id = window.setInterval(() => setNow(Date.now() / 1000), 1000);
    return () => window.clearInterval(id);
  }, [job.state]);
  useEffect(() => {
    ref.current?.scrollTo({ top: ref.current.scrollHeight });
  }, [job.lines.length, all]);
  const elapsed = (job.ended_unix ?? now) - job.started_unix;
  const frac = fraction(job);
  return (
    <Box tone={job.state === "failed" ? "crit" : job.state === "done" ? "ok" : undefined}>
      <div className="mb-2 flex flex-wrap items-center gap-2">
        {job.state === "running" && <Loader2 className="size-4 animate-spin text-accent" />}
        {job.state === "done" && <CheckCircle2 className="size-4 text-ok" />}
        {job.state === "failed" && <XCircle className="size-4 text-crit" />}
        <span className="font-semibold">{t.wizard.job.states[job.state]}</span>
        {job.step > 0 && <span className="text-muted">{fill(t.wizard.job.step, { n: f.int(job.step), total: f.int(job.total), label: p.jobSteps[job.label] ?? job.label })}</span>}
        {job.sub != null && job.state === "running" && <span className="text-[12px] text-dim">{f.int(Math.round(job.sub * 100))}٪</span>}
        <span className="ms-auto text-[12px] text-dim">{fill(t.wizard.job.elapsed, { time: f.duration(elapsed) })}</span>
      </div>
      <div className="h-2 overflow-hidden rounded-full bg-raised">
        <div className={clsx("h-full rounded-full transition-all duration-500", job.state === "failed" ? "bg-crit" : job.state === "done" ? "bg-ok" : "bg-accent")} style={{ width: `${Math.max(2, frac * 100)}%` }} />
      </div>
      {job.error && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={jobError(i18n, job.error)} /></div>}
      <button className="mt-2 text-[12px] text-muted hover:text-fg" onClick={() => setAll(!all)}>
        {all ? t.wizard.job.lessLog : t.wizard.job.moreLog}
      </button>
      <pre ref={ref} dir="ltr" className={clsx("mt-1 overflow-auto rounded-lg border border-line bg-bg/70 p-2 font-mono text-[11px] leading-[1.55] text-muted", all ? "max-h-80" : "max-h-32")}>
        {(all ? job.lines : job.lines.slice(-10)).join("\n") || "…"}
      </pre>
    </Box>
  );
}

/** The board's sudo password: the login password the Station holds, or one typed here (never kept). */
function useSudo(key: string | null) {
  const profiles = useStore((s) => s.profiles);
  const login = !!profiles.find((x) => x.profile.id === key && (x.has_password || x.profile.auth === "password"));
  const [pw, setPw] = useState("");
  const [useLogin, setUseLogin] = useState(true);
  const args = (): [string | null, boolean] => [pw || null, useLogin && login && !pw];
  return { pw, setPw, useLogin, setUseLogin, login, args, ready: !!pw || (useLogin && login) };
}

function SudoBox({ s }: { s: ReturnType<typeof useSudo> }) {
  const { p } = useProv();
  return (
    <div className="mt-3 rounded-lg border border-line bg-raised/50 p-3">
      <div className="mb-1.5 text-[12.5px] font-medium">{p.common.sudo}</div>
      {s.login && (
        <label className="mb-2 flex items-center gap-2 text-[12.5px] text-muted">
          <input type="checkbox" checked={s.useLogin} onChange={(e) => s.setUseLogin(e.target.checked)} />
          {p.common.useLogin}
        </label>
      )}
      {(!s.login || !s.useLogin) && <input className={clsx(inputCls, "mono")} dir="ltr" type="password" value={s.pw} onChange={(e) => s.setPw(e.target.value)} placeholder="sudo" />}
    </div>
  );
}

function Notes({ notes, tone }: { notes: ProvNote[]; tone?: "crit" }) {
  const { p, f, fill, lang } = useProv();
  if (!notes.length) return null;
  return (
    <ul className={clsx("mt-2 list-disc space-y-0.5 ps-5 text-[12.5px]", tone === "crit" ? "text-crit" : "text-muted")}>
      {notes.map((n, i) => (
        <li key={`${n.code}-${i}`}>
          <BidiText text={noteText(p, n, f, fill, lang)} />
        </li>
      ))}
    </ul>
  );
}

/** Re-runs `load` whenever the board's snapshot changes (a refresh after each job). */
function useSnapTick(key: string | null): number | undefined {
  return useStore((s) => (key ? s.boards[key]?.snapshot?.at_unix : undefined));
}

// ─────────────────────────── board tools ───────────────────────────

/** Getting a missing board tool: from the GitHub release (gh) or a file on this computer. `kind` and `l4t` pick
 * the release's files (the plugin package of the board's own L4T release). */
function GetTool({ kind, l4t, onGot }: { kind: "gstreamer" | "cmake"; l4t?: string | null; onGot: () => void }) {
  const i18n = useProv();
  const { p, fill, f } = i18n;
  const [busy, setBusy] = useState<string | null>(null);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [names, setNames] = useState<string[] | null>(null);
  useEffect(() => {
    void prov()
      .then((b) => b.releaseNames(l4t ?? null))
      .then((n) => setNames(n.filter((x) => (kind === "cmake" ? x.startsWith("cmake-") : x.startsWith("nvidia-l4t-gstreamer_")))))
      .catch(() => setNames([]));
  }, [kind, l4t]);
  return (
    <div className="mt-2 flex flex-wrap items-center gap-2">
      {names && names.length > 0 && <Button
        size="sm"
        busy={busy === "dl"}
        icon={<Cloud className="size-3.5" />}
        onClick={async () => {
          setBusy("dl");
          setMsg(null);
          try {
            const got = await (await prov()).downloadTools(names ?? []);
            setMsg({ ok: true, text: fill(p.tools.downloaded, { n: f.int(got.length) }) });
            onGot();
          } catch (e) {
            setMsg({ ok: false, text: provError(i18n, e) });
          } finally {
            setBusy(null);
          }
        }}
      >
        {busy === "dl" ? p.tools.downloading : p.tools.download}
      </Button>}
      <Button
        size="sm"
        variant="ghost"
        busy={busy === "pick"}
        icon={<FolderOpen className="size-3.5" />}
        onClick={async () => {
          const path = await api.pickFile(p.tools.pick, ["deb", "gz"]);
          if (!path) return;
          setBusy("pick");
          setMsg(null);
          try {
            const t = await (await prov()).importTool(path);
            setMsg({ ok: true, text: `${t.name} · ${t.verified ? p.common.verified : p.common.unverified}` });
            onGot();
          } catch (e) {
            setMsg({ ok: false, text: provError(i18n, e) });
          } finally {
            setBusy(null);
          }
        }}
      >
        {p.tools.pick}
      </Button>
      {msg && <span className={clsx("text-[12px]", msg.ok ? "text-ok" : "text-crit")}><BidiText text={msg.text} /></span>}
    </div>
  );
}

function ToolLine({ t }: { t: ToolFile }) {
  const { p, f } = useProv();
  return (
    <div className="flex flex-wrap items-center gap-2 text-[12px]">
      <Mono>{t.name}</Mono>
      <span className="text-dim">{f.bytes(t.size)}</span>
      <Badge tone={t.verified ? "ok" : "warn"}>{t.verified ? p.common.verified : p.common.unverified}</Badge>
      <span className="text-dim">{p.tools.source[t.source] ?? t.source}</span>
    </div>
  );
}

// ─────────────────────────── the camera's software ───────────────────────────

/** NVIDIA's GStreamer plugins for the board's L4T: checked, planned, installed, checked again. */
export function CameraSoftwarePanel({ boardKey, onState }: { boardKey: string; onState?: (ok: boolean) => void }) {
  const i18n = useProv();
  const { p, fill, f } = i18n;
  const [cs, setCs] = useState<CameraSoftware | null>(null);
  const [plan, setPlan] = useState<CameraPlan | null>(null);
  const [jobId, setJobId] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const sudo = useSudo(boardKey);
  const job = useBoardJob(jobId);
  const autoPlanned = useRef(false);
  const load = useCallback(async () => {
    setBusy("load");
    setErr(null);
    try {
      setCs(await (await prov()).cameraSoftware(boardKey));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [boardKey]);
  const makePlan = useCallback(async () => {
    setBusy("plan");
    setErr(null);
    try {
      setPlan(await (await prov()).cameraPlan(boardKey));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [boardKey]);
  useEffect(() => void load(), [load]);
  useEffect(() => onState?.(!!cs?.ok), [cs?.ok, onState]);
  // missing plugins and a package at hand: the plan is made right away (it only reads the board)
  useEffect(() => {
    if (cs && !cs.ok && cs.deb && !plan && !autoPlanned.current) {
      autoPlanned.current = true;
      void makePlan();
    }
  }, [cs, plan, makePlan]);
  useEffect(() => {
    if (job?.state === "done") {
      setPlan(null);
      void load();
    }
  }, [job?.state, load]);
  const missing = cs ? Object.entries(cs.facts.elements).filter(([, v]) => !v).map(([k]) => k) : [];
  const start = async () => {
    if (!plan) return;
    setBusy("start");
    setErr(null);
    try {
      const [pw, ul] = sudo.args();
      setJobId(await (await prov()).cameraStart(boardKey, plan.id, pw, ul));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <Box>
      <Title icon={<Camera className="size-4" />}>{p.camsw.title}</Title>
      {!cs ? (
        <Row state={busy === "load" ? "busy" : "unknown"}>{p.common.busy}</Row>
      ) : cs.ok ? (
        <Row state="ok">
          <BidiText text={fill(p.camsw.ok, { version: cs.facts.plugin_version ?? "—" })} />
        </Row>
      ) : (
        <>
          <Row state="fail">
            <BidiText text={fill(p.camsw.missing, { elements: joinList(i18n.lang, missing) })} />
            <div className="text-[12px] text-muted">{fill(p.camsw.l4t, { l4t: cs.facts.l4t ?? "?" })}</div>
          </Row>
          <p className="mt-1 text-[12.5px] text-muted"><BidiText text={p.camsw.intro} /></p>
          {cs.deb ? (
            <div className="mt-2"><ToolLine t={cs.deb} /></div>
          ) : (
            <Box tone="warn" className="mt-2">
              <BidiText text={fill(p.tools.noMatch, { want: cs.no_deb?.want ?? cs.facts.l4t ?? "?", have: joinList(i18n.lang, cs.no_deb?.have ?? []) || "—" })} />
              <GetTool kind="gstreamer" l4t={cs.facts.l4t} onGot={() => void load()} />
            </Box>
          )}
        </>
      )}
      {busy === "plan" && <Row state="busy"><BidiText text={p.camsw.planning} /></Row>}
      {plan && !jobId && (
        <div className="mt-3 rounded-lg border border-line p-3">
          {plan.installed && <p className="mb-2 text-[12.5px] text-info">{p.camsw.installed}</p>}
          <div className="text-[12.5px] font-medium">{fill(p.camsw.deps, { n: f.int(plan.check.depends.length) })}</div>
          <ul className="mt-1 max-h-40 space-y-0.5 overflow-auto text-[12px]">
            {plan.check.depends.map((d) => (
              <li key={d.text} className="flex flex-wrap items-center gap-2">
                {d.ok ? <CheckCircle2 className="size-3.5 text-ok" /> : <XCircle className="size-3.5 text-crit" />}
                <Mono>{d.text}</Mono>
                <span className="text-dim">{d.ok ? fill(p.camsw.depOk, { have: d.have ?? "" }) : p.camsw.depMissing}</span>
              </li>
            ))}
          </ul>
          {plan.restart_hil && <p className="mt-2 text-[12px] text-dim"><BidiText text={p.camsw.restartNote} /></p>}
          <Notes notes={plan.notes} />
          {plan.problems.length > 0 && (
            <>
              <div className="mt-2 text-[12.5px] font-medium text-crit">{p.common.problems}</div>
              <Notes notes={plan.problems} tone="crit" />
            </>
          )}
          <Commands lines={plan.commands} />
          <SudoBox s={sudo} />
          <Button className="mt-3" variant="primary" busy={busy === "start"} disabled={plan.problems.length > 0 || !sudo.ready} icon={<ShieldCheck className="size-4" />} onClick={() => void start()}>
            {p.camsw.start}
          </Button>
        </div>
      )}
      {!cs?.ok && cs?.deb && !plan && !jobId && busy !== "plan" && (
        <Button className="mt-2" size="sm" icon={<RefreshCw className="size-3.5" />} onClick={() => void makePlan()}>
          {p.camsw.plan}
        </Button>
      )}
      {job && <div className="mt-3"><JobPanel job={job} /></div>}
      {job?.state === "failed" && (
        <Button className="mt-2" size="sm" icon={<RefreshCw className="size-3.5" />} onClick={() => (setJobId(null), void makePlan())}>
          {p.common.again}
        </Button>
      )}
      {err && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={err} /></div>}
      <div className="mt-2">
        <Button size="sm" variant="ghost" busy={busy === "load"} icon={<RefreshCw className="size-3.5" />} onClick={() => void load()}>
          {p.common.recheck}
        </Button>
      </div>
    </Box>
  );
}

/** One real frame through nvarguscamerasrc. */
export function CaptureTest({ boardKey, onState }: { boardKey: string; onState?: (ok: boolean) => void }) {
  const i18n = useProv();
  const { p, fill, f } = i18n;
  const [c, setC] = useState<Capture | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const sudo = useSudo(boardKey);
  useEffect(() => onState?.(!!c?.ok), [c?.ok, onState]);
  const run = async () => {
    setBusy(true);
    setErr(null);
    try {
      const [pw, ul] = sudo.args();
      setC(await (await prov()).capture(boardKey, pw, ul));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Box tone={c?.ok ? "ok" : undefined}>
      <Title icon={<Camera className="size-4" />}>{p.capture.title}</Title>
      <p className="text-[12.5px] text-muted"><BidiText text={p.capture.intro} /></p>
      {!sudo.login && <SudoBox s={sudo} />}
      <Button className="mt-2" variant={c?.ok ? "secondary" : "primary"} busy={busy} disabled={!sudo.ready} icon={<Camera className="size-4" />} onClick={() => void run()}>
        {p.capture.start}
      </Button>
      {c && (
        <div className="mt-3">
          {c.ok ? (
            <Row state="ok"><BidiText text={fill(p.capture.ok, { w: f.int(c.width ?? 0), h: f.int(c.height ?? 0), size: f.bytes(c.bytes) })} /></Row>
          ) : (
            <Row state="fail"><BidiText text={fill(p.capture.failed, { error: c.error ?? "?" })} /></Row>
          )}
          {c.stopped.length > 0 && <div className="text-[12px] text-dim">{fill(p.capture.stopped, { units: joinList(i18n.lang, c.stopped) })}</div>}
          {!c.ok && /nvarguscamerasrc|nvvidconv/.test(c.error ?? "") && <div className="mt-1 text-[12.5px] text-warn"><BidiText text={p.capture.noPlugin} /></div>}
          {c.jpeg_b64 && <img alt="" className="mt-2 max-h-72 rounded-lg border border-line" src={`data:image/jpeg;base64,${c.jpeg_b64}`} />}
        </div>
      )}
      {err && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={err} /></div>}
    </Box>
  );
}

// ─────────────────────────── BASIR built on the board ───────────────────────────

const DEFAULT_REPO = "/home/jabbari/BASIR_HIL";

/** The commit to build (main's tip by default), the plan, the job, the rollback. */
export function BuildPanel({ boardKey, data, setData, onState }: { boardKey: string; data: Record<string, unknown>; setData: (k: string, v: unknown) => void; onState?: (s: { ok: boolean; done: boolean; commit: string | null }) => void }) {
  const i18n = useProv();
  const { p, f, fill } = i18n;
  const [repo, setRepo] = useState<string>((data.code_repo as string) || DEFAULT_REPO);
  const [info, setInfo] = useState<RepoInfo | null>(null);
  const [rev, setRev] = useState<string>((data.code_rev as string) || "");
  const [other, setOther] = useState("");
  const [switchAfter, setSwitchAfter] = useState(data.code_switch !== false);
  const [plan, setPlan] = useState<BuildPlan | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [jobId, setJobId] = useState<string | null>((data.build_job as string) || null);
  const job = useBoardJob(jobId);
  const sudo = useSudo(boardKey);
  const snapAt = useSnapTick(boardKey);
  useEffect(() => {
    void prov().then((b) => b.codeInfo(repo).then(setInfo).catch((e) => setErr(provError(i18n, e))));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [repo]);
  const makePlan = useCallback(async () => {
    setBusy("plan");
    setErr(null);
    try {
      setPlan(await (await prov()).buildPlan(boardKey, repo, rev || null, switchAfter));
    } catch (e) {
      setPlan(null);
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [boardKey, repo, rev, switchAfter]);
  // the plan follows the choice, and the board after each job
  useEffect(() => {
    if (job?.state === "running") return;
    void makePlan();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [makePlan, job?.state === "done"]);
  const running = job?.state === "running";
  const done = plan?.state === "current";
  useEffect(() => onState?.({ ok: done, done: job?.state === "done", commit: plan?.commit.short ?? null }), [done, job?.state, plan?.commit.short, onState]);
  // the commit the final check expects: the one a build (or a switch to a built one) installed; a rollback clears it
  useEffect(() => {
    if (job?.state === "done" && job.kind === "board_build" && plan) setData("build_commit", plan.commit.short);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [job?.state]);
  void snapAt;
  const start = async () => {
    if (!plan) return;
    setBusy("start");
    setErr(null);
    try {
      const [pw, ul] = sudo.args();
      const id = await (await prov()).buildStart(boardKey, plan.id, pw, ul);
      setJobId(id);
      setData("build_job", id);
      if (plan.old) setData("build_prev", plan.old.name);
      setData("build_target", plan.commit.short);
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
  };
  // the rollback: its plan first (what is switched, restarted, made), then the operator's confirmation
  const [rb, setRb] = useState<SwitchPlan | null>(null);
  const planRollback = async (to: string) => {
    setBusy("rollback");
    setErr(null);
    try {
      setRb(await (await prov()).switchPlan(boardKey, to));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
  };
  const rollback = async () => {
    if (!rb) return;
    setBusy("rollback");
    setErr(null);
    try {
      const [pw, ul] = sudo.args();
      const id = await (await prov()).switchStart(boardKey, rb.id, pw, ul);
      setJobId(id);
      setData("build_job", id);
      setData("build_prev", rb.from);
      setData("build_commit", null);
      setRb(null);
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
  };
  const choices = useMemo(() => {
    const seen = new Set<string>();
    const out: { value: string; label: string }[] = [];
    for (const b of info?.branches ?? []) {
      if (seen.has(b.commit)) continue;
      seen.add(b.commit);
      out.push({ value: b.refs[0], label: `${b.refs.join(", ")} · ${b.short} · ${b.subject.slice(0, 70)}` });
    }
    for (const c of info?.recent ?? []) {
      if (seen.has(c.commit)) continue;
      seen.add(c.commit);
      out.push({ value: c.short, label: `${c.short} · ${f.date(c.date_unix)} · ${c.subject.slice(0, 70)}` });
    }
    return out;
  }, [info, f]);
  const prev = (data.build_prev as string) || null;
  return (
    <Box>
      <Title icon={<Hammer className="size-4" />}>{p.build.title}</Title>
      <p className="text-[12.5px] text-muted"><BidiText text={p.build.intro} /></p>
      <div className="mt-3 grid grid-cols-1 gap-3 md:grid-cols-2">
        <Field label={p.build.repo}>
          <div className="flex gap-2">
            <input className={clsx(inputCls, "mono")} dir="ltr" value={repo} onChange={(e) => setRepo(e.target.value)} onBlur={() => setData("code_repo", repo)} disabled={running} />
            <Button disabled={running} onClick={async () => { const x = await api.pickFolder(p.build.pickRepo, repo); if (x) { setRepo(x); setData("code_repo", x); } }} icon={<FolderOpen className="size-4" />} />
          </div>
        </Field>
        <Field label={p.build.commit}>
          <select
            className={inputCls}
            dir="ltr"
            disabled={running}
            value={choices.some((c) => c.value === rev) || !rev ? rev : "__other"}
            onChange={(e) => {
              const v = e.target.value === "__other" ? other : e.target.value;
              if (e.target.value !== "__other") {
                setRev(v);
                setData("code_rev", v || null);
              } else setRev(other || "__other");
            }}
          >
            <option value="">{`${p.build.defaultMain}${info?.default ? ` · ${info.default.short}` : ""}`}</option>
            {choices.map((c) => (
              <option key={c.value} value={c.value}>
                {c.label}
              </option>
            ))}
            <option value="__other">{p.build.other}</option>
          </select>
        </Field>
      </div>
      {(rev === "__other" || (!!rev && !choices.some((c) => c.value === rev))) && (
        <div className="mt-2 flex gap-2">
          <input className={clsx(inputCls, "mono")} dir="ltr" placeholder="feature/poori · 7948b22" value={other} onChange={(e) => setOther(e.target.value)} />
          <Button disabled={!other.trim()} onClick={() => (setRev(other.trim()), setData("code_rev", other.trim()))}>{p.build.plan}</Button>
        </div>
      )}
      {info && !info.ok && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={fill(p.build.noRepo, { error: info.error ?? "" })} /></div>}
      <label className="mt-2 flex items-center gap-2 text-[12.5px] text-muted">
        <input type="checkbox" checked={switchAfter} disabled={running} onChange={(e) => (setSwitchAfter(e.target.checked), setData("code_switch", e.target.checked))} />
        {p.build.switchAfter}
      </label>
      {busy === "plan" && <Row state="busy"><BidiText text={p.build.planning} /></Row>}
      {plan && !running && <BuildPlanView plan={plan} />}
      {plan && !running && plan.problems.some((x) => x.code === "build.no_cmake") && <GetTool kind="cmake" onGot={() => void makePlan()} />}
      {plan && !running && plan.state !== "build" && <CmakeLine boardKey={boardKey} plan={plan} onDone={() => void makePlan()} />}
      {plan && !running && plan.state !== "current" && (
        <>
          <SudoBox s={sudo} />
          <Button className="mt-3" variant="primary" busy={busy === "start"} disabled={plan.problems.length > 0 || !sudo.ready} icon={<Play className="size-4" />} onClick={() => void start()}>
            {plan.state === "built" ? fill(p.build.startSwitchOnly, { build: plan.build }) : plan.switch ? p.build.start : p.build.startBuildOnly}
          </Button>
          {plan.state === "build" && <p className="mt-2 text-[12px] text-dim"><BidiText text={p.build.time} /></p>}
        </>
      )}
      {job && <div className="mt-3"><JobPanel job={job} /></div>}
      {job?.state === "done" && plan?.state === "current" && <Row state="ok"><BidiText text={fill(p.build.done, { build: plan.build })} /></Row>}
      {prev && plan?.old && prev !== plan.old.name && !running && !rb && (
        <div className="mt-3 flex flex-wrap items-center gap-2 rounded-lg border border-line p-2.5">
          <Undo2 className="size-4 text-muted" />
          <span className="flex-1 text-[12.5px] text-muted"><BidiText text={p.build.rollbackHint} /></span>
          <Button size="sm" busy={busy === "rollback"} icon={<RotateCcw className="size-3.5" />} onClick={() => void planRollback(prev)}>
            {fill(p.build.rollback, { build: prev })}
          </Button>
        </div>
      )}
      {rb && !running && (
        <div className="mt-3 rounded-lg border border-line p-3 text-[12px]">
          <div className="text-[12.5px] font-medium">{p.switch.title}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-2"><Mono>{rb.from ?? "—"}</Mono><span className="text-dim">→</span><Mono className="font-semibold text-accent">{rb.to}</Mono></div>
          <div className="mt-1 text-muted">{p.switch.logs}: <Mono>{rb.logs.join(", ")}</Mono></div>
          <div className="text-muted">{p.switch.units}: <Mono>{rb.units.join(", ") || "—"}</Mono></div>
          {rb.units.includes("basir-bridge.service") && <div className="text-dim"><BidiText text={p.switch.bridgeSlow} /></div>}
          <Notes notes={rb.notes} />
          {rb.problems.length > 0 && <Notes notes={rb.problems} tone="crit" />}
          <Commands lines={rb.commands} />
          <div className="mt-2 flex flex-wrap gap-2">
            <Button size="sm" variant="primary" busy={busy === "rollback"} disabled={rb.problems.length > 0 || !sudo.ready} icon={<RotateCcw className="size-3.5" />} onClick={() => void rollback()}>
              {fill(p.build.rollback, { build: rb.to })}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setRb(null)}>{i18n.t.common.cancel}</Button>
          </div>
        </div>
      )}
      {err && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={err} /></div>}
    </Box>
  );
}

/** CMake for later builds, when this plan builds nothing. */
function CmakeLine({ boardKey, plan, onDone }: { boardKey: string; plan: BuildPlan; onDone: () => void }) {
  const i18n = useProv();
  const { p, fill } = i18n;
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  if (!plan.cmake_upload && !msg) return null;
  return (
    <div className="mt-2 flex flex-wrap items-center gap-2 rounded-lg border border-line p-2.5 text-[12.5px]">
      {plan.cmake_upload && <span className="flex-1 text-muted"><BidiText text={fill(p.build.cmakeMissing, { name: plan.cmake_upload.name })} /></span>}
      {plan.cmake_upload && (
        <Button
          size="sm"
          busy={busy}
          onClick={async () => {
            setBusy(true);
            setMsg(null);
            try {
              const r = await (await prov()).cmakeInstall(boardKey);
              setMsg({ ok: true, text: fill(p.build.cmakeDone, { version: r.version, path: r.path }) });
              onDone();
            } catch (e) {
              setMsg({ ok: false, text: provError(i18n, e) });
            } finally {
              setBusy(false);
            }
          }}
        >
          {p.build.cmakeInstall}
        </Button>
      )}
      {msg && <span className={clsx("w-full text-[12px]", msg.ok ? "text-ok" : "text-crit")}><BidiText text={msg.text} /></span>}
    </div>
  );
}

function BuildPlanView({ plan }: { plan: BuildPlan }) {
  const { p, f, fill, lang } = useProv();
  return (
    <div className="mt-3 space-y-3 rounded-lg border border-line p-3">
      <div className="text-[13px] font-semibold"><BidiText text={fill(p.build.installs, { short: plan.commit.short, subject: plan.commit.subject })} /></div>
      {plan.old && <div className="text-[12.5px] text-muted"><BidiText text={fill(p.build.running, { build: plan.old.name, commit: plan.old.commit?.slice(0, 7) ?? "?" })} /></div>}
      {plan.state === "current" && <Row state="ok"><BidiText text={p.build.current} /></Row>}
      {plan.state === "built" && <Row state="ok"><BidiText text={fill(p.build.built, { build: plan.build })} /></Row>}
      {plan.state === "build" && plan.newer != null && <Row state={plan.newer ? "ok" : "warn"}>{plan.newer ? p.build.newer : p.build.notNewer}</Row>}
      {plan.problems.length > 0 && (
        <Box tone="crit">
          <div className="font-medium">{p.common.problems}</div>
          <Notes notes={plan.problems} tone="crit" />
        </Box>
      )}
      {plan.state === "build" && (
        <>
          {plan.carry.length > 0 && (
            <div>
              <div className="text-[12.5px] font-medium">{p.build.carry}</div>
              <div className="text-[12px] text-dim"><BidiText text={p.build.carryWhy} /></div>
              <ul className="mt-1 space-y-0.5 text-[12px]">
                {plan.carry.map((c) => (
                  <li key={c.rel} className="flex flex-wrap items-center gap-2">
                    <Mono>{c.rel}</Mono>
                    {c.rewrite && <Badge tone="info">{p.build.rewrite}</Badge>}
                  </li>
                ))}
              </ul>
            </div>
          )}
          {plan.merges.map((m) => (
            <div key={m.rel}>
              <div className="text-[12.5px] font-medium">{p.build.merge}: <Mono>{m.rel}</Mono></div>
              <div className="text-[12px] text-dim"><BidiText text={p.build.mergeWhy} /></div>
              <div className="mt-1 text-[12px]"><BidiText text={fill(p.build.appended, { sections: joinList(lang, m.appended.map((s) => `[${s}]`)) || "—" })} /></div>
              {m.differing.length > 0 && (
                <details className="mt-1 text-[12px]">
                  <summary className="cursor-pointer text-muted">{`${p.build.differing} (${f.int(m.differing.length)})`}</summary>
                  <table className="mt-1 w-full text-[11.5px]" dir="ltr">
                    <thead>
                      <tr className="text-dim"><th className="text-start font-normal">key</th><th className="text-start font-normal">{p.build.board}</th><th className="text-start font-normal">{p.build.git}</th></tr>
                    </thead>
                    <tbody>
                      {m.differing.map((d) => (
                        <tr key={d.key} className="border-t border-line/60">
                          <td className="py-0.5 font-mono">{d.key}</td>
                          <td className="py-0.5 font-mono text-ok">{d.board ?? "—"}</td>
                          <td className="py-0.5 font-mono text-dim">{d.git ?? "—"}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </details>
              )}
              <Diff lines={m.diff} />
            </div>
          ))}
          {plan.keep_board.length > 0 && (
            <div>
              <div className="text-[12.5px] font-medium">{p.build.keepBoard}</div>
              {plan.keep_board.map((k) => (
                <details key={k.rel} className="text-[12px]">
                  <summary className="cursor-pointer"><Mono>{k.rel}</Mono></summary>
                  <Diff lines={k.git_diff} />
                </details>
              ))}
            </div>
          )}
          {plan.configs && (
            <div data-section="build-configs">
              <div className="text-[12.5px] font-medium">{p.build.configs}</div>
              <div className="text-[12px]">
                <BidiText text={fill(p.build.configsKeep, { keep: joinList(lang, plan.configs.keep), n: f.int(plan.configs.archived.length), archive: plan.configs.archive.replace(/^\/home\/[^/]+\//, "~/") })} />
              </div>
              {plan.configs.hil ? (
                <Row state="ok">
                  <BidiText text={fill(p.build.hilMade, { hil: plan.configs.hil, flight: plan.configs.flight ?? "—" })} />
                </Row>
              ) : (
                <Row state="warn">{p.build.hilWhy[plan.configs.hil_why ?? ""] ?? plan.configs.hil_why}</Row>
              )}
              {plan.configs.archived.length > 0 && (
                <details className="mt-1 text-[12px]">
                  <summary className="cursor-pointer text-muted">{f.int(plan.configs.archived.length)}</summary>
                  <pre dir="ltr" className="mt-1 max-h-40 overflow-auto rounded bg-bg/70 p-2 font-mono text-[11px] text-muted">{plan.configs.archived.join("\n")}</pre>
                </details>
              )}
            </div>
          )}
          {plan.git_changed > 0 && (
            <details className="text-[12px]">
              <summary className="cursor-pointer text-muted">{fill(p.build.gitChanged, { n: f.int(plan.git_changed) })}</summary>
              <pre dir="ltr" className="mt-1 rounded bg-bg/70 p-2 font-mono text-[11px] text-muted">{plan.git_changed_examples.join("\n")}</pre>
            </details>
          )}
          <details className="text-[12px]">
            <summary className="cursor-pointer text-muted">{p.build.cache}</summary>
            <table className="mt-1 w-full text-[11.5px]" dir="ltr">
              <tbody>
                {plan.cache.map((c) => (
                  <tr key={c.key} className="border-t border-line/60">
                    <td className="py-0.5 pe-2 font-mono">{c.key}</td>
                    <td className="py-0.5 font-mono">{c.value ?? "—"}</td>
                    <td className="py-0.5 ps-2">
                      {c.exists === false && <span className="text-crit">{p.build.missingPath}</span>}
                      {c.replaced && <span className="text-info">{fill(p.build.replaced, { old: c.replaced })}</span>}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </details>
          <div className="space-y-0.5 text-[12px] text-muted">
            <div><BidiText text={plan.cmake_upload ? fill(p.build.cmakeSend, { name: plan.cmake_upload.name }) : fill(p.build.cmakeHave, { path: plan.cmake ?? "—" })} /></div>
            <div><BidiText text={fill(p.build.space, { need: f.bytes(plan.need), free: plan.free != null ? f.bytes(plan.free) : "?" })} /></div>
            {plan.clock_skew_s != null && <div><BidiText text={fill(p.build.clock, { skew: f.skew(plan.clock_skew_s) })} /></div>}
          </div>
        </>
      )}
      {plan.switch && plan.state !== "current" && (
        <div className="text-[12px]">
          <div className="text-[12.5px] font-medium">{p.switch.title}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-2"><Mono>{plan.switch.from ?? "—"}</Mono><span className="text-dim">→</span><Mono className="font-semibold text-accent">{plan.switch.to}</Mono></div>
          <div className="mt-1 text-muted">{p.switch.logs}: <Mono>{plan.switch.logs.join(", ")}</Mono></div>
          <div className="text-dim"><BidiText text={p.switch.logsWhy} /></div>
          <div className="mt-1 text-muted">{p.switch.units}: <Mono>{plan.switch.units.join(", ") || "—"}</Mono></div>
          {plan.switch.units.includes("basir-bridge.service") && <div className="text-dim"><BidiText text={p.switch.bridgeSlow} /></div>}
        </div>
      )}
      <Notes notes={plan.notes} />
      <Commands lines={plan.commands} />
    </div>
  );
}

// ─────────────────────────── after the restore ───────────────────────────

/** Folders a restore left as root's, handed back to the user. */
export function OwnersPanel({ boardKey }: { boardKey: string }) {
  const i18n = useProv();
  const { p, fill } = i18n;
  const [list, setList] = useState<NotOwned[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const sudo = useSudo(boardKey);
  const load = useCallback(() => void prov().then((b) => b.owners(boardKey).then(setList).catch((e) => setErr(provError(i18n, e)))),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [boardKey]);
  useEffect(load, [load]);
  if (!list) return null;
  return (
    <Box tone={list.length ? "warn" : undefined}>
      <Title icon={<UserCheck className="size-4" />}>{p.owners.title}</Title>
      {list.length === 0 ? (
        <Row state="ok">{p.owners.ok}</Row>
      ) : (
        <>
          <Row state="fail"><BidiText text={fill(p.owners.bad, { paths: joinList(i18n.lang, list.map((x) => x.path)) })} /></Row>
          {!sudo.login && <SudoBox s={sudo} />}
          <Button
            className="mt-2"
            size="sm"
            variant="primary"
            busy={busy}
            disabled={!sudo.ready}
            onClick={async () => {
              setBusy(true);
              setErr(null);
              try {
                const [pw, ul] = sudo.args();
                setList(await (await prov()).ownersFix(boardKey, list.map((x) => x.path), pw, ul));
              } catch (e) {
                setErr(provError(i18n, e));
              } finally {
                setBusy(false);
              }
            }}
          >
            {p.owners.fix}
          </Button>
        </>
      )}
      {err && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={err} /></div>}
    </Box>
  );
}

/** The `.prev_*` copies and unit-file copies a restore set aside, with their sizes, deleted in one go. */
export function CleanupPanel({ boardKey }: { boardKey: string }) {
  const i18n = useProv();
  const { p, f, fill } = i18n;
  const [plan, setPlan] = useState<CleanupPlan | null>(null);
  const [sel, setSel] = useState<Set<string>>(new Set());
  const [out, setOut] = useState<CleanupOutcome | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const sudo = useSudo(boardKey);
  const load = async () => {
    setBusy("list");
    setErr(null);
    try {
      const pl = await (await prov()).cleanupPlan(boardKey);
      setPlan(pl);
      setSel(new Set(pl.items.map((i) => i.path)));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
  };
  const chosen = plan?.items.filter((i) => sel.has(i.path)) ?? [];
  const size = chosen.reduce((a, b) => a + b.bytes, 0);
  return (
    <Box>
      <Title icon={<Trash2 className="size-4" />}>{p.cleanup.title}</Title>
      <p className="text-[12.5px] text-muted"><BidiText text={p.cleanup.intro} /></p>
      {!plan && (
        <Button className="mt-2" size="sm" busy={busy === "list"} icon={<RefreshCw className="size-3.5" />} onClick={() => void load()}>
          {p.cleanup.list}
        </Button>
      )}
      {plan && plan.items.length === 0 && <Row state="ok">{p.cleanup.none}</Row>}
      {plan && plan.items.length > 0 && (
        <>
          <ul className="mt-2 space-y-1 text-[12px]">
            {plan.items.map((i) => (
              <li key={i.path} className="flex items-center gap-2">
                <input type="checkbox" checked={sel.has(i.path)} onChange={(e) => setSel((s) => { const n = new Set(s); if (e.target.checked) n.add(i.path); else n.delete(i.path); return n; })} />
                <Mono className="min-w-0 flex-1 truncate">{i.path}</Mono>
                <span className="shrink-0 text-dim">{`${f.bytes(i.bytes)}${i.partial ? "+" : ""}`}</span>
              </li>
            ))}
          </ul>
          <div className="mt-1 text-[12px] text-muted">{fill(p.cleanup.total, { size: f.bytes(plan.total) })}</div>
          <Commands lines={chosen.map((i) => `sudo rm -rf ${i.path}`)} />
          {!sudo.login && <SudoBox s={sudo} />}
          <Button
            className="mt-2"
            variant="danger"
            busy={busy === "run"}
            disabled={!chosen.length || !sudo.ready}
            icon={<Trash2 className="size-4" />}
            onClick={async () => {
              if (!window.confirm(fill(p.cleanup.confirm, { n: f.int(chosen.length) }))) return;
              setBusy("run");
              setErr(null);
              try {
                const [pw, ul] = sudo.args();
                setOut(await (await prov()).cleanupRun(boardKey, plan.id, chosen.map((i) => i.path), pw, ul));
                setPlan(null);
              } catch (e) {
                setErr(provError(i18n, e));
              } finally {
                setBusy(null);
              }
            }}
          >
            {fill(p.cleanup.start, { n: f.int(chosen.length), size: f.bytes(size) })}
          </Button>
        </>
      )}
      {out && (
        <div className="mt-2">
          <Row state={out.failed.length ? "warn" : "ok"}><BidiText text={fill(p.cleanup.done, { n: f.int(out.removed.length), size: f.bytes(out.freed) })} /></Row>
          {out.failed.length > 0 && <div className="text-[12px] text-crit"><BidiText text={fill(p.cleanup.failed, { items: joinList(i18n.lang, out.failed.map((x) => x[0])) })} /></div>}
        </div>
      )}
      {err && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={err} /></div>}
    </Box>
  );
}

// ─────────────────────────── maps, DEM, BASIR's restart loop ───────────────────────────

/** The active config's paths, refreshed with every snapshot. */
export function usePaths(boardKey: string | null): [PathsView | null, () => void] {
  const [v, setV] = useState<PathsView | null>(null);
  const at = useSnapTick(boardKey);
  const load = useCallback(() => {
    if (!boardKey) return;
    void prov().then((b) => b.configPaths(boardKey).then(setV).catch(() => setV(null)));
  }, [boardKey]);
  useEffect(load, [load, at]);
  return [v, load];
}

/** "BASIR is restarting every few seconds because X is missing." */
export function RestartLoopBanner({ view }: { view: PathsView | null }) {
  const { p, f, fill, lang } = useProv();
  const l = view?.restart_loop;
  if (!l) return null;
  const what = l.binary_missing ? p.loop.binary : l.config_missing ? p.loop.config : joinList(lang, l.missing.map((m) => `${m.key} (${m.path})`));
  return (
    <Box tone="crit">
      <div className="flex items-start gap-2">
        <TriangleAlert className="mt-0.5 size-4 shrink-0 text-crit" />
        <div>
          <div className="font-semibold">{p.loop.title}</div>
          <div className="text-[12.5px]"><BidiText text={what ? fill(p.loop.because, { what, n: f.int(l.restarts) }) : fill(p.loop.unknown, { n: f.int(l.restarts) })} /></div>
        </div>
      </div>
    </Box>
  );
}

/** The active config's tiles or DEM path: there or not, what else the board holds, the path written in. */
export function PathPanel({ boardKey, which, view, reload, onState }: { boardKey: string; which: "maps" | "dem"; view: PathsView | null; reload: () => void; onState?: (ok: boolean) => void }) {
  const i18n = useProv();
  const { p, t, fill } = i18n;
  const requestAction = useStore((s) => s.requestAction);
  const [map, setMap] = useState<MapCopy | null>(null);
  const [busy, setBusy] = useState(false);
  const ps = which === "maps" ? view?.tiles_root : view?.dem;
  const key = which === "maps" ? "map.tiles_root" : "map.dem_path";
  const candidates = (which === "maps" ? view?.tile_candidates : view?.dem_candidates)?.filter((c) => c !== ps?.path) ?? [];
  // tiles: read the board's tile folder as BASIR does (metadata.json, the zooms the config loads)
  useEffect(() => {
    if (which !== "maps" || !ps?.exists) return;
    void api.mapCopy({ kind: "board", key: boardKey }, true).then(setMap).catch(() => setMap(null));
  }, [which, ps?.exists, ps?.path, boardKey]);
  const faults = [...(map?.inventory.meta_faults ?? []), ...(map?.config_faults ?? [])];
  const hard = faults.some((x) => ["nometa", "notiles", "badzoom", "cfg_missing"].includes(x.code));
  const ok = !!ps?.exists && (which === "dem" || !hard);
  useEffect(() => onState?.(ok), [ok, onState]);
  if (!view) return <Row state="busy">{p.common.busy}</Row>;
  if (!view.config) return <Box tone="warn"><BidiText text={p.paths.noConfig} /></Box>;
  return (
    <Box tone={ok ? "ok" : undefined}>
      <Title icon={<FolderOpen className="size-4" />}>{p.paths.title}</Title>
      <div className="text-[12px] text-dim"><BidiText text={fill(p.paths.config, { path: view.config })} /></div>
      <Row state={!ps ? "unknown" : ps.exists ? "ok" : "fail"}>
        <Mono>{`${key} = ${ps?.value ?? "—"}`}</Mono>
        <span className={clsx("ms-2 text-[12px]", ps?.exists ? "text-ok" : "text-crit")}>{ps ? (ps.exists ? p.paths.exists : p.paths.missing) : ""}</span>
      </Row>
      {faults.length > 0 && (
        <ul className="mt-1 list-disc ps-5 text-[12px] text-warn">
          {faults.map((x, i) => (
            <li key={i}>{fill(t.maps.faults[x.code as keyof typeof t.maps.faults] ?? x.code, { z: x.z ?? "", text: x.text ?? "" })}</li>
          ))}
        </ul>
      )}
      {which === "maps" && map && faults.some((x) => ["nometa", "ghost", "hidden", "badzoom"].includes(x.code)) && (
        <Button className="mt-2" size="sm" busy={busy} onClick={async () => { setBusy(true); try { await api.fixMapMeta({ kind: "board", key: boardKey }); setMap(await api.mapCopy({ kind: "board", key: boardKey }, true)); } finally { setBusy(false); } }}>
          {t.maps.fixMeta}
        </Button>
      )}
      {!ps?.exists && candidates.length > 0 && (
        <div className="mt-2">
          <div className="text-[12px] text-muted">{p.paths.candidates}</div>
          {candidates.map((c) => (
            <div key={c} className="mt-1 flex flex-wrap items-center gap-2">
              <Mono>{c}</Mono>
              <Button size="sm" onClick={() => requestAction(boardKey, { kind: "set_config_values", config: view.config ?? "", changes: [{ key, value: c }] }, reload)}>
                {p.paths.set}
              </Button>
            </div>
          ))}
        </div>
      )}
      <Button className="mt-2" size="sm" variant="ghost" icon={<RefreshCw className="size-3.5" />} onClick={reload}>
        {p.common.recheck}
      </Button>
    </Box>
  );
}

// ─────────────────────────── the final check ───────────────────────────

function itemText(p: ProvisionDict, it: ReadyItem, f: ReturnType<typeof useI18n>["f"], fill: ReturnType<typeof useI18n>["fill"], lang: string) {
  const tx = p.ready.items[it.id] ?? { t: it.id, ok: "", bad: "" };
  const params = Object.fromEntries(Object.entries(it.params).map(([k, v]) => [k, fmtParam(v, f, k, lang)]));
  return { title: tx.t, body: fill(it.state === "ok" ? tx.ok : tx.bad, params) };
}

/** Green or red, each red with its fix: an action (planned and confirmed), a restart, a step of the wizard. */
export function FinalReadiness({ boardKey, expect, goStep, onState }: { boardKey: string; expect: string | null; goStep: (step: string) => void; onState?: (ready: boolean) => void }) {
  const i18n = useProv();
  const { p, f, fill, t } = i18n;
  const requestAction = useStore((s) => s.requestAction);
  const [fc, setFc] = useState<FinalCheck | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [jobId, setJobId] = useState<string | null>(null);
  const job = useBoardJob(jobId);
  const sudo = useSudo(boardKey);
  const load = useCallback(async () => {
    setBusy("check");
    setErr(null);
    try {
      setFc(await (await prov()).finalCheck(boardKey, expect));
    } catch (e) {
      setErr(provError(i18n, e));
    } finally {
      setBusy(null);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [boardKey, expect]);
  useEffect(() => void load(), [load]);
  useEffect(() => {
    if (job && job.state !== "running") void load();
  }, [job, load]);
  useEffect(() => onState?.(!!fc?.ready), [fc?.ready, onState]);
  const red = fc?.items.filter((i) => i.state === "fail").length ?? 0;
  const fix = async (it: ReadyItem) => {
    const fx = it.fix;
    if (!fx) return;
    setErr(null);
    if (fx.kind === "action") requestAction(boardKey, fx.action, () => void load());
    else if (fx.kind === "step") goStep(fx.step);
    else if (fx.kind === "restart") {
      setBusy(it.id);
      try {
        const [pw, ul] = sudo.args();
        setJobId(await (await prov()).restart(boardKey, pw, ul));
      } catch (e) {
        setErr(provError(i18n, e));
      } finally {
        setBusy(null);
      }
    } else if (fx.kind === "ownership") {
      setBusy(it.id);
      try {
        const [pw, ul] = sudo.args();
        await (await prov()).ownersFix(boardKey, fx.paths, pw, ul);
        await load();
      } catch (e) {
        setErr(provError(i18n, e));
      } finally {
        setBusy(null);
      }
    }
  };
  return (
    <Box tone={fc ? (fc.ready ? "ok" : "crit") : undefined}>
      <Title icon={<ShieldCheck className="size-4" />}>{p.ready.title}</Title>
      <p className="text-[12.5px] text-muted"><BidiText text={p.ready.intro} /></p>
      {!fc && busy === "check" && <Row state="busy">{p.common.busy}</Row>}
      {fc && <div className={clsx("mt-2 font-semibold", fc.ready ? "text-ok" : "text-crit")}>{fc.ready ? p.ready.allGreen : fill(p.ready.notReady, { n: f.int(red) })}</div>}
      <RestartLoopBanner view={fc ? { config: null, tiles_root: null, dem: null, models: [], other_missing: [], tile_candidates: [], dem_candidates: [], restart_loop: fc.restart_loop } : null} />
      {fc && (
        <div className="mt-2 divide-y divide-line">
          {fc.items.map((it) => {
            const tx = itemText(p, it, f, fill, i18n.lang);
            return (
              <div key={it.id} className="flex items-center gap-3 py-1.5">
                <div className="min-w-0 flex-1">
                  <Row state={it.state}>
                    <div className="font-medium">{tx.title}</div>
                    {tx.body && <div className="text-[12px] text-muted"><BidiText text={tx.body} /></div>}
                  </Row>
                </div>
                {it.fix && it.state !== "ok" && (
                  <Button size="sm" variant={it.state === "fail" ? "primary" : "secondary"} busy={busy === it.id} disabled={(it.fix.kind === "restart" || it.fix.kind === "ownership") && !sudo.ready} onClick={() => void fix(it)}>
                    {it.fix.kind === "step" ? `${p.ready.goStep}: ${t.wizard.steps[it.fix.step]?.t ?? it.fix.step}` : p.ready.fix}
                  </Button>
                )}
              </div>
            );
          })}
        </div>
      )}
      {!sudo.login && fc?.items.some((i) => i.fix && (i.fix.kind === "restart" || i.fix.kind === "ownership")) && <SudoBox s={sudo} />}
      {job && <div className="mt-3"><JobPanel job={job} /></div>}
      {err && <div className="mt-2 text-[12.5px] text-crit"><BidiText text={err} /></div>}
      <Button className="mt-2" size="sm" busy={busy === "check"} icon={<RefreshCw className="size-3.5" />} onClick={() => void load()}>
        {p.ready.check}
      </Button>
    </Box>
  );
}

export type { ToolFile };
