import clsx from "clsx";
import { Archive, ArchiveRestore, ArrowRightLeft, Copy, Database, FileCog, FilePen, FilePlus2, FolderX, HardDriveUpload, KeyRound, Loader2, ShieldAlert, Terminal, Trash2, TriangleAlert } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { Action, ActionOutcome, DiffLine, ErrorInfo, Plan, PlanStep } from "../lib/types";
import { BidiText, Button, Dialog, inputCls, Mono } from "./ui";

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

function StepView({ s, n }: { s: PlanStep; n: number }) {
  const { t, f, fill, dir } = useI18n();
  const arrow = dir === "rtl" ? "←" : "→";
  let icon = <Terminal className="size-4" />;
  let title: React.ReactNode = null;
  let body: React.ReactNode = null;
  if (s.kind === "edit_file") {
    icon = <FilePen className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.edit, { path: s.path.split("/").slice(-2).join("/") })} />;
    body = <Diff lines={s.diff} />;
  } else if (s.kind === "copy_file") {
    icon = <Copy className="size-4" />;
    title = t.actions.steps.copy;
    body = (
      <div className="mt-1 text-[12px]">
        <Mono>{s.src}</Mono> <span className="text-dim">{arrow}</span> <Mono>{s.dst}</Mono>
      </div>
    );
  } else if (s.kind === "create_file") {
    icon = <FilePlus2 className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.create, { path: s.path.split("/").slice(-2).join("/") })} />;
    body = <Diff lines={s.preview} />;
  } else if (s.kind === "make_dataset") {
    icon = <Database className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.dataset, { dst: s.dst.split("/").slice(-2).join("/") })} />;
  } else if (s.kind === "switch_link") {
    icon = <ArrowRightLeft className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.link, { link: s.link.split("/").pop() ?? s.link })} />;
    body = (
      <div className="mt-1 flex flex-wrap items-center gap-2 text-[12.5px]">
        <Mono>{s.from || "—"}</Mono>
        <span className="text-dim">{arrow}</span>
        <Mono className="font-semibold text-accent">{s.to}</Mono>
      </div>
    );
  } else if (s.kind === "install_file") {
    icon = <HardDriveUpload className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.install, { what: t.actions.installWhat[s.what] ?? s.what, path: s.path })} />;
    body = (
      <div className="mt-1 text-[12px] text-muted">
        <Mono>{`${s.path} · ${f.bytes(s.size)} · md5 ${s.md5.slice(0, 12)}… · ${s.mode}`}</Mono>
      </div>
    );
  } else if (s.kind === "delete_dir") {
    icon = <Trash2 className="size-4 text-crit" />;
    title = <BidiText text={fill(t.actions.steps.deleteDir, { name: s.path.split("/").pop() ?? s.path })} />;
    body = (
      <div className="mt-1 text-[12px] text-muted">
        <Mono>{`${s.path} · ${s.measured ? "" : "≥ "}${f.bytes(s.bytes)} · ${f.int(s.files)} files · ${f.int(s.images)} img`}</Mono>
      </div>
    );
  } else if (s.kind === "trash_file") {
    icon = <ArchiveRestore className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.trash, { name: s.path.split("/").pop() ?? s.path })} />;
    body = (
      <div className="mt-1 text-[12px]">
        <Mono>{s.path}</Mono> <span className="text-dim">{arrow}</span> <Mono>{s.dst}</Mono>
      </div>
    );
  } else if (s.kind === "sudo_edit_file") {
    icon = <FileCog className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.sudoEdit, { path: s.path })} />;
    body = <Diff lines={s.diff} />;
  } else if (s.kind === "archive_move") {
    icon = <Archive className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.archiveOne, { name: s.path.split("/").pop() ?? s.path })} />;
    body = (
      <div className="mt-1 text-[12px]">
        <Mono>{s.path}</Mono> <span className="text-dim">{arrow}</span> <Mono>{s.dst}</Mono>
      </div>
    );
  } else if (s.kind === "remove_empty_dir") {
    icon = <FolderX className="size-4" />;
    title = <BidiText text={fill(t.actions.steps.rmdir, { name: s.path.split("/").pop() ?? s.path })} />;
  } else {
    title = t.actions.sudoWhat[s.what] ?? s.what;
    body = (
      <div className="mt-1 text-[12px] text-muted">
        <Mono>{`sudo ${s.command}`}</Mono>
      </div>
    );
  }
  return (
    <li className="flex gap-3">
      <span className="mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-full bg-raised text-[12px] font-semibold text-muted">{f.int(n)}</span>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5 text-[13.5px] font-medium">
          <span className="text-muted">{icon}</span>
          {title}
          {(s.kind === "sudo" || s.kind === "install_file" || s.kind === "sudo_edit_file") && <KeyRound className="size-3.5 text-warn" />}
        </div>
        {body}
      </div>
    </li>
  );
}

type Move = Extract<PlanStep, { kind: "archive_move" }>;
/** The steps as shown: a run of moves into (or out of) one folder is one item, its names a click away. */
type Shown = { one: PlanStep; at: number } | { moves: Move[]; dir: string; back: boolean; at: number };

const dirOf = (p: string) => p.slice(0, p.lastIndexOf("/"));

function shownSteps(steps: PlanStep[]): Shown[] {
  const out: Shown[] = [];
  steps.forEach((s, i) => {
    const last = out[out.length - 1];
    if (s.kind === "archive_move") {
      const back = s.path.includes("/.config_archive/");
      const dir = dirOf(s.dst);
      if (last && "moves" in last && last.dir === dir && last.back === back) last.moves.push(s);
      else out.push({ moves: [s], dir, back, at: i });
    } else out.push({ one: s, at: i });
  });
  return out;
}

function MovesView({ m, n }: { m: Extract<Shown, { moves: Move[] }>; n: number }) {
  const { t, f, fill } = useI18n();
  const short = m.dir.replace(/^\/home\/[^/]+\//, "~/");
  return (
    <li className="flex gap-3">
      <span className="mt-0.5 flex size-6 shrink-0 items-center justify-center rounded-full bg-raised text-[12px] font-semibold text-muted">{f.int(n)}</span>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5 text-[13.5px] font-medium">
          <span className="text-muted">{m.back ? <ArchiveRestore className="size-4" /> : <Archive className="size-4" />}</span>
          <BidiText text={fill(m.back ? t.actions.steps.archiveBack : t.actions.steps.archive, { n: f.int(m.moves.length), dir: short })} />
        </div>
        <details className="mt-1 text-[12px]">
          <summary className="cursor-pointer select-none text-muted">{t.common.details}</summary>
          <ul className="mt-1 max-h-48 overflow-auto rounded-md border border-line bg-bg/60 px-2 py-1 font-mono text-[11.5px] leading-[1.6]" dir="ltr">
            {m.moves.map((x) => (
              <li key={x.path} className="truncate">
                {x.path.split("/").pop()}
                {x.what !== "config" && <span className="text-dim"> · {t.configs.kinds[x.what] ?? x.what}</span>}
              </li>
            ))}
          </ul>
        </details>
      </div>
    </li>
  );
}

function StepsList({ steps }: { steps: PlanStep[] }) {
  return (
    <ol className="space-y-3">
      {shownSteps(steps).map((x, k) => ("moves" in x ? <MovesView key={x.at} m={x} n={k + 1} /> : <StepView key={x.at} s={x.one} n={k + 1} />))}
    </ol>
  );
}

/** What a step does, in a few words (the progress line while a plan runs). */
function stepText(s: PlanStep, t: ReturnType<typeof useI18n>["t"], fill: ReturnType<typeof useI18n>["fill"]): string {
  const two = (p: string) => p.split("/").slice(-2).join("/");
  const leaf = (p: string) => p.split("/").pop() ?? p;
  switch (s.kind) {
    case "edit_file":
      return fill(t.actions.steps.edit, { path: two(s.path) });
    case "copy_file":
      return t.actions.steps.copy;
    case "create_file":
      return fill(t.actions.steps.create, { path: two(s.path) });
    case "make_dataset":
      return fill(t.actions.steps.dataset, { dst: two(s.dst) });
    case "switch_link":
      return fill(t.actions.steps.link, { link: leaf(s.link) });
    case "install_file":
      return fill(t.actions.steps.install, { what: t.actions.installWhat[s.what] ?? s.what, path: s.path });
    case "sudo_edit_file":
      return fill(t.actions.steps.sudoEdit, { path: s.path });
    case "delete_dir":
      return fill(t.actions.steps.deleteDir, { name: leaf(s.path) });
    case "trash_file":
      return fill(t.actions.steps.trash, { name: leaf(s.path) });
    case "archive_move":
      return fill(t.actions.steps.archiveOne, { name: leaf(s.path) });
    case "remove_empty_dir":
      return fill(t.actions.steps.rmdir, { name: leaf(s.path) });
    case "sudo":
      return t.actions.sudoWhat[s.what] ?? s.what;
  }
}

export function actionTitle(a: Action, t: ReturnType<typeof useI18n>["t"], fill: ReturnType<typeof useI18n>["fill"]): string {
  const base = (p: string) => p.split("/").pop() ?? p;
  switch (a.kind) {
    case "service":
      return fill(t.actions.titles.service, { op: t.actions.ops[a.op], unit: a.unit.replace(".service", "") });
    case "add_no_viz":
      return fill(t.actions.titles.add_no_viz, { build: a.build });
    case "select_config":
      return fill(t.actions.titles.select_config, { config: base(a.config) });
    case "set_config_values":
      return fill(t.actions.titles.set_config_values, { config: base(a.config) });
    case "carry_config":
      return fill(t.actions.titles.carry_config, { config: base(a.config), to_build: a.to_build });
    case "switch_build":
      return fill(t.actions.titles.switch_build, { to_build: a.to_build });
    case "set_clock":
      return t.actions.titles.set_clock;
    case "disable_legacy_agent":
      return t.actions.titles.disable_legacy_agent;
    case "activate":
      return fill(t.actions.titles.activate, { config: base(a.config) });
    case "prepare_hil":
      return fill(t.actions.titles.prepare_hil, { recording: base(a.recording), name: a.name });
    case "set_power_mode":
      return fill(t.actions.titles.set_power_mode, { mode: a.mode });
    case "apply_calibration":
      return fill(t.actions.titles.apply_calibration, { label: a.label, config: base(a.config) });
    case "set_mode":
      return t.actions.titles.set_mode;
    case "enable_services":
      return t.actions.titles.enable_services;
    case "prepare_uart":
      return t.actions.titles.prepare_uart;
    case "install_camera_driver":
      return fill(t.actions.titles.install_camera_driver, { carrier: t.wizard.carriers[a.carrier]?.name ?? a.carrier });
    case "power":
      return a.op === "poweroff" ? t.actions.titles.power_poweroff : t.actions.titles.power_reboot;
    case "delete_recordings":
      return fill(t.actions.titles.delete_recordings, { n: String(a.paths.length) });
    case "delete_configs":
      return fill(t.actions.titles.delete_configs, { n: String(a.configs.length) });
    case "tidy_configs":
      return t.actions.titles.tidy_configs;
    case "restore_configs":
      return fill(t.actions.titles.restore_configs, { name: base(a.archive) });
    case "make_serial_hil": {
      const chose = a.recording || a.data_file || a.images_dir || a.tiles_root || a.dem_path;
      return chose ? t.actions.titles.make_serial_hil : t.actions.titles.resync_serial_hil;
    }
  }
}

/** Plan, read, confirm, run: every change to a board goes through here. */
export function PlanDialog() {
  const i18n = useI18n();
  const { t, fill } = i18n;
  const req = useStore((s) => s.actionRequest);
  const close = useStore((s) => s.closeAction);
  const toast = useStore((s) => s.toast);
  const profiles = useStore((s) => s.profiles);
  const [plan, setPlan] = useState<Plan | null>(null);
  const [err, setErr] = useState<ErrorInfo | null>(null);
  const [pw, setPw] = useState("");
  const [useLogin, setUseLogin] = useState(true);
  const [running, setRunning] = useState(false);
  const [outcome, setOutcome] = useState<ActionOutcome | null>(null);
  // the step the board runs now (stopping BASIR → shutting down), as the core reports it
  const [now, setNow] = useState<{ step: number; total: number } | null>(null);
  const loginPw = !!profiles.find((p) => p.profile.id === req?.boardKey && (p.has_password || p.profile.auth === "password"));

  useEffect(() => {
    setPlan(null);
    setErr(null);
    setPw("");
    setOutcome(null);
    setUseLogin(true);
    if (!req) return;
    let gone = false;
    api
      .planAction(req.boardKey, req.action)
      .then((p) => !gone && setPlan(p))
      .catch((e) => !gone && setErr(asError(e)));
    return () => {
      gone = true;
    };
  }, [req]);

  useEffect(() => {
    setNow(null);
    if (!plan) return;
    let live = true;
    let off: (() => void) | undefined;
    void api
      .onActionProgress((p) => p.plan_id === plan.id && setNow({ step: p.step, total: p.total }))
      .then((u) => {
        if (live) off = u;
        else u();
      });
    return () => {
      live = false;
      off?.();
    };
  }, [plan]);

  if (!req) return null;
  const title = actionTitle(req.action, t, fill);
  const danger = req.action.kind === "switch_build" || req.action.kind === "power" || req.action.kind === "delete_recordings" || (req.action.kind === "service" && req.action.op === "stop");
  const simple = !!plan && plan.steps.every((st) => st.kind === "sudo") && plan.notes.length === 0;
  const run = async () => {
    if (!plan) return;
    setRunning(true);
    setErr(null);
    try {
      const out = await api.runAction(req.boardKey, plan.id, pw || null, useLogin && loginPw && !pw);
      setOutcome(out);
      if (out.ok) {
        toast({ kind: "success", title: t.actions.done, body: title });
        const done = req.onDone;
        close();
        done?.(out);
      }
    } catch (e) {
      const er = asError(e);
      setErr(er);
      if (er.code === "sudo.rejected" || er.code === "sudo.needed") setUseLogin(false);
    } finally {
      setRunning(false);
    }
  };
  const errText = (e: ErrorInfo) =>
    e.code === "demo.action" ? t.actions.demo : e.code === "demo.plan" ? t.actions.demoPlan : i18n.error(e.code).title + (i18n.error(e.code).hint ? ` ${i18n.error(e.code).hint}` : "");
  return (
    <Dialog
      open
      wide={!simple}
      z={60}
      onClose={() => !running && close()}
      title={title}
      tone={danger ? "crit" : undefined}
      footer={
        <>
          <Button variant="ghost" onClick={close} disabled={running}>
            {t.common.cancel}
          </Button>
          <Button variant={danger ? "danger" : "primary"} busy={running} disabled={!plan || (plan.needs_sudo && !pw && !(useLogin && loginPw))} onClick={() => void run()}>
            {t.actions.run}
          </Button>
        </>
      }
    >
      {!plan && !err && (
        <div className="flex items-center gap-2 py-6 text-[13px] text-muted">
          <Loader2 className="size-4 animate-spin" />
          {t.actions.planning}
        </div>
      )}
      {plan && (
        <div className="space-y-4">
          <div className="flex items-center gap-2 rounded-lg border border-accent/30 bg-accent-soft px-3 py-2 text-[13px]">
            <ShieldAlert className="size-4 text-accent" />
            <BidiText text={fill(t.actions.onBoard, { hostname: plan.hostname ?? "—", serial: plan.serial ?? "—" })} />
          </div>
          {running && (
            <div className="flex items-center gap-2 rounded-lg border border-line bg-raised/60 px-3 py-2 text-[13px]" role="status" data-progress>
              <Loader2 className="size-4 shrink-0 animate-spin text-accent" />
              <BidiText
                text={
                  now && plan.steps[now.step]
                    ? fill(t.actions.progress, { n: String(now.step + 1), total: String(now.total), what: stepText(plan.steps[now.step], t, fill) })
                    : t.actions.starting
                }
              />
            </div>
          )}
          {plan.notes.length > 0 && (
            <ul className="space-y-1.5">
              {plan.notes.map((nt, i) => (
                <li key={i} className="flex items-start gap-2 rounded-lg border border-warn/30 bg-warn-soft/60 px-3 py-2 text-[12.5px]">
                  <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warn" />
                  <BidiText text={i18n.planNote(nt)} />
                </li>
              ))}
            </ul>
          )}
          {simple ? (
            <details className="text-[12.5px] text-muted">
              <summary className="cursor-pointer select-none">{t.common.details}</summary>
              <div className="mt-2">
                <StepsList steps={plan.steps} />
              </div>
            </details>
          ) : (
            <>
              <div>
                <div className="mb-2 text-[12.5px] font-semibold text-muted">{t.actions.stepsTitle}</div>
                <StepsList steps={plan.steps} />
              </div>
              {req.action.kind !== "delete_recordings" && req.action.kind !== "power" && <p className="text-[12px] text-dim">{t.actions.backupNote}</p>}
            </>
          )}
          {plan.needs_sudo && (
            <div className="rounded-lg border border-line bg-raised/50 p-3">
              <div className="mb-2 flex items-center gap-1.5 text-[13px] font-medium">
                <KeyRound className="size-4 text-warn" />
                {t.actions.sudo}
              </div>
              {loginPw && (
                <label className="mb-2 flex items-center gap-2 text-[12.5px] text-muted">
                  <input type="checkbox" checked={useLogin} onChange={(e) => setUseLogin(e.target.checked)} />
                  {t.actions.useLogin}
                </label>
              )}
              {(!loginPw || !useLogin) && (
                <input className={clsx(inputCls, "mono")} dir="ltr" type="password" autoComplete="off" value={pw} onChange={(e) => setPw(e.target.value)} placeholder="sudo" />
              )}
            </div>
          )}
        </div>
      )}
      {err && (
        <div className="mt-3 rounded-lg border border-crit/35 bg-crit-soft px-3 py-2 text-[13px] text-crit">
          <BidiText text={errText(err)} />
          {!err.code.startsWith("demo") && err.message && (
            <div className="mt-1 text-[12px] text-dim">
              <Mono>{err.message}</Mono>
            </div>
          )}
        </div>
      )}
      {outcome && !outcome.ok && (
        <div className="mt-3 rounded-lg border border-crit/35 bg-crit-soft px-3 py-2 text-[13px]">
          <div className="font-semibold text-crit">{t.actions.failed}</div>
          <Mono>{outcome.error}</Mono>
        </div>
      )}
    </Dialog>
  );
}
