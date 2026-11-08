// The new-board wizard: a full-screen stepper that takes a new Jetson from a box to a BASIR board.
// Each step has an animated illustration, says what to do, does what the Station can do itself and
// checks the result; "next" opens when the check passes (or the operator confirms by hand where that is
// sensible). Progress is saved per board in the Station's data folder, so it can be left and continued.

import clsx from "clsx";
import { ArrowLeft, ArrowRight, Check, ChevronsDownUp, CircleDot, Languages, Moon, Plus, Rocket, SkipForward, Sun, Trash2, Undo2, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../../i18n";
import { api, asError } from "../../lib/api";
import { useStore } from "../../lib/store";
import type { WizardEnv, WizardState, WizardStepId } from "../../lib/types";
import { Badge, BidiText, Button, IconButton } from "../ui";
import {
  CameraDriverStep,
  CameraStep,
  CarrierStep,
  ConfigStep,
  DemStep,
  FirstBootStep,
  FlashStep,
  IdentityStep,
  KitStep,
  MapsStep,
  RecoveryStep,
  ServicesStep,
  SoftwareStep,
  SummaryStep,
  type StepProps,
} from "./WizardSteps";
import { CarrierPicture } from "./WizardArt";

type Group = "prep" | "flash" | "basir" | "done";

interface StepDef {
  id: WizardStepId;
  group: Group;
  /** The operator may confirm by hand and go on. */
  override: boolean;
  /** The step can be skipped. */
  skip: boolean;
}

export const STEPS: StepDef[] = [
  { id: "carrier", group: "prep", override: false, skip: false },
  { id: "kit", group: "prep", override: true, skip: true },
  { id: "recovery", group: "prep", override: true, skip: true },
  { id: "identity", group: "prep", override: false, skip: false },
  { id: "flash", group: "flash", override: true, skip: true },
  { id: "firstboot", group: "flash", override: false, skip: false },
  { id: "camera_driver", group: "basir", override: true, skip: true },
  { id: "software", group: "basir", override: true, skip: true },
  { id: "services", group: "basir", override: true, skip: true },
  { id: "config", group: "basir", override: false, skip: true },
  { id: "dem", group: "basir", override: true, skip: true },
  { id: "maps", group: "basir", override: true, skip: true },
  { id: "camera", group: "basir", override: true, skip: true },
  // the final readiness check: finishing needs it all green, or the operator's own confirmation
  { id: "summary", group: "done", override: true, skip: false },
];

const GROUPS: Group[] = ["prep", "flash", "basir", "done"];

function newState(): WizardState {
  return {
    id: `wiz-${Math.random().toString(36).slice(2, 10)}${Date.now().toString(36)}`,
    carrier: "seeed_a603",
    step: "carrier",
    done: [],
    skipped: [],
    kit_dir: null,
    archives_dir: null,
    user: "vns",
    hostname: "vns-04",
    ip_cidr: "10.0.0.3/24",
    module: null,
    module_serial: null,
    board_serial: null,
    profile_id: null,
    kit_job: null,
    flash_job: null,
    flash_ok: null,
    created_unix: 0,
    updated_unix: 0,
    finished: false,
    data: {},
  };
}

/** Saved wizards to continue, or a new one. */
function StartScreen({ onPick }: { onPick: (w: WizardState) => void }) {
  const { t, f, fill } = useI18n();
  const [list, setList] = useState<WizardState[] | null>(null);
  const load = useCallback(() => void api.wizardList().then((l) => setList(l.filter((x) => !x.finished))).catch(() => setList([])), []);
  useEffect(load, [load]);
  useEffect(() => {
    if (list && list.length === 0) onPick(newState());
  }, [list, onPick]);
  if (!list || list.length === 0) return <div className="skeleton m-auto h-40 w-[480px]" />;
  return (
    <div className="mx-auto w-full max-w-3xl space-y-4 p-6">
      <div>
        <h2 className="text-[20px] font-bold">{t.wizard.resumeTitle}</h2>
        <p className="mt-1 text-[13px] text-muted">{t.wizard.resumeHint}</p>
      </div>
      {list.map((w) => {
        const idx = STEPS.findIndex((s) => s.id === w.step);
        return (
          <div key={w.id} className="flex items-center gap-4 rounded-2xl border border-line bg-card p-3">
            <div className="h-20 w-28 shrink-0">{w.carrier && <CarrierPicture carrier={w.carrier as never} />}</div>
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-semibold">{w.hostname || "—"}</span>
                <bdi className="mono text-[12px] text-muted">{w.ip_cidr}</bdi>
                {w.module && <Badge>{w.module}</Badge>}
              </div>
              <div className="text-[12.5px] text-muted">
                {fill(t.wizard.stepOf, { n: f.int(idx + 1), total: f.int(STEPS.length) })}: {t.wizard.steps[w.step]?.t ?? w.step} · {f.ago(w.updated_unix)}
              </div>
            </div>
            <Button variant="primary" onClick={() => onPick(w)}>
              {t.wizard.resume}
            </Button>
            <Button
              variant="ghost"
              icon={<Trash2 className="size-4" />}
              onClick={async () => {
                if (!window.confirm(t.wizard.forgetConfirm)) return;
                await api.wizardDelete(w.id);
                load();
              }}
            >
              {t.wizard.forget}
            </Button>
          </div>
        );
      })}
      <Button icon={<Plus className="size-4" />} onClick={() => onPick(newState())}>
        {t.wizard.startNew}
      </Button>
    </div>
  );
}

function StepIcon({ state, n }: { state: "done" | "skipped" | "current" | "todo"; n: number }) {
  const { f } = useI18n();
  return (
    <span
      className={clsx(
        "flex size-6 shrink-0 items-center justify-center rounded-full text-[11.5px] font-bold transition-colors",
        state === "done" && "bg-ok text-card",
        state === "skipped" && "bg-warn-soft text-warn",
        state === "current" && "bg-accent text-accent-fg ring-4 ring-accent/20",
        state === "todo" && "bg-raised text-muted",
      )}
    >
      {state === "done" ? <Check className="size-3.5" /> : state === "skipped" ? <SkipForward className="size-3" /> : f.int(n)}
    </span>
  );
}

export function Wizard() {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const wiz = useStore((s) => s.wizard);
  const close = useStore((s) => s.closeWizard);
  const minimize = useStore((s) => s.minimizeWizard);
  const toast = useStore((s) => s.toast);
  const lang = useStore((s) => s.lang);
  const setLang = useStore((s) => s.setLang);
  const theme = useStore((s) => s.theme);
  const setTheme = useStore((s) => s.setTheme);
  const [env, setEnv] = useState<WizardEnv | null>(null);
  const [w, setW] = useState<WizardState | null>(null);
  const [ok, setOk] = useState(false);
  const [manual, setManual] = useState(false);
  const [art, setArtNode] = useState<ReactNode>(null);
  const mainRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void api.wizardEnv().then(setEnv).catch((e) => toast({ kind: "error", title: asError(e).message }));
  }, [toast]);
  // open a saved wizard by id
  useEffect(() => {
    if (!wiz?.id || w?.id === wiz.id) return;
    void api.wizardList().then((l) => {
      const found = l.find((x) => x.id === wiz.id);
      if (found) setW(found);
    });
  }, [wiz?.id, w?.id]);
  // saved shortly after every change; nothing secret is in it
  useEffect(() => {
    if (!w) return;
    const id = window.setTimeout(() => void api.wizardSave(w).catch(() => undefined), 400);
    return () => window.clearTimeout(id);
  }, [w]);
  useEffect(() => {
    if (w && wiz && wiz.id !== w.id) useStore.setState({ wizard: { ...wiz, id: w.id } });
  }, [w, wiz]);
  // closed: the next opening starts from the list of saved set-ups
  useEffect(() => {
    if (!wiz) setW(null);
  }, [wiz]);

  const update = useCallback((p: Partial<WizardState>) => setW((x) => (x ? { ...x, ...p } : x)), []);
  const setData = useCallback((k: string, v: unknown) => setW((x) => (x ? { ...x, data: { ...x.data, [k]: v } } : x)), []);
  const onOk = useCallback((v: boolean) => setOk(v), []);
  const setArt = useCallback((n: ReactNode) => setArtNode(n), []);
  const idx = w ? Math.max(0, STEPS.findIndex((s) => s.id === w.step)) : 0;
  const def = STEPS[idx];
  useEffect(() => {
    setOk(false);
    setManual(false);
    setArtNode(null);
    mainRef.current?.scrollTo({ top: 0 });
  }, [def.id]);
  const carrier = useMemo(() => env?.carriers.find((c) => c.carrier === w?.carrier) ?? null, [env, w?.carrier]);
  const stepTitle = useCallback((id: string) => t.wizard.steps[id]?.t ?? id, [t]);

  if (!wiz || wiz.minimized) return null;

  const go = (to: number) => {
    if (!w) return;
    const n = Math.max(0, Math.min(STEPS.length - 1, to));
    update({ step: STEPS[n].id });
  };
  const next = () => {
    if (!w) return;
    if (def.id === "summary") {
      setW({ ...w, finished: true });
      void api.wizardSave({ ...w, finished: true }).finally(close);
      toast({ kind: "success", title: t.wizard.finished, body: w.hostname });
      return;
    }
    const done = w.done.includes(def.id) ? w.done : [...w.done, def.id];
    const data = manual && !ok ? { ...w.data, [`manual_${def.id}`]: true } : w.data;
    setW({ ...w, done, skipped: w.skipped.filter((s) => s !== def.id), data, step: STEPS[idx + 1].id });
  };
  const skip = () => {
    if (!w) return;
    const skipped = w.skipped.includes(def.id) ? w.skipped : [...w.skipped, def.id];
    setW({ ...w, skipped, done: w.done.filter((s) => s !== def.id), step: STEPS[idx + 1].id });
  };
  const canNext = ok || (def.override && manual);
  const props: StepProps | null = w && env ? { w, update, setData, env, carrier, onOk, art: setArt } : null;
  const doneCount = w ? STEPS.filter((s) => w.done.includes(s.id)).length : 0;
  const stepText = t.wizard.steps[def.id];

  return (
    <div className="fixed inset-0 z-[55] flex flex-col bg-bg" role="dialog" aria-modal aria-label={t.wizard.title}>
      <header className="flex h-14 shrink-0 items-center gap-3 border-b border-line bg-panel px-4">
        <Rocket className="size-5 text-accent" />
        <div className="min-w-0">
          <div className="text-[15px] font-bold leading-5">{t.wizard.title}</div>
          {w && (
            <div className="truncate text-[11.5px] text-dim">
              {[t.wizard.carriers[w.carrier ?? ""]?.name, w.hostname, w.ip_cidr].filter(Boolean).join(" · ")}
            </div>
          )}
        </div>
        <div className="flex-1" />
        {w && <span className="hidden text-[12px] text-muted md:inline">{fill(t.wizard.progress, { done: f.int(doneCount), total: f.int(STEPS.length - 1) })}</span>}
        <IconButton label="فارسی / English" onClick={() => setLang(lang === "fa" ? "en" : "fa")}>
          <span className="flex items-center gap-0.5 text-[11.5px] font-semibold">
            <Languages className="size-4" />
            {lang === "fa" ? "EN" : "فا"}
          </span>
        </IconButton>
        <IconButton label="theme" onClick={() => setTheme(theme === "light" ? "dark" : "light")}>
          {theme === "light" ? <Moon className="size-4" /> : <Sun className="size-4" />}
        </IconButton>
        <Button variant="ghost" icon={<ChevronsDownUp className="size-4" />} onClick={minimize} disabled={!w}>
          {t.wizard.minimize}
        </Button>
        <Button
          variant="ghost"
          icon={<X className="size-4" />}
          onClick={() => {
            // the last change is saved now, not after the usual short pause
            if (w) void api.wizardSave(w).catch(() => undefined);
            close();
          }}
        >
          {t.wizard.close}
        </Button>
      </header>
      {w && (
        <div className="h-1 shrink-0 bg-raised">
          <div className="h-full bg-accent transition-all duration-700" style={{ width: `${(100 * doneCount) / (STEPS.length - 1)}%` }} />
        </div>
      )}
      {!w || !env ? (
        <div className="flex min-h-0 flex-1 overflow-y-auto">{env ? <StartScreen onPick={(x) => setW(x)} /> : <div className="skeleton m-auto h-40 w-[480px]" />}</div>
      ) : (
        <div className="flex min-h-0 flex-1">
          {/* the steps */}
          <aside className="hidden w-[260px] shrink-0 overflow-y-auto border-e border-line bg-panel px-3 py-4 lg:block">
            {GROUPS.map((g) => (
              <div key={g} className="mb-3">
                <div className="mb-1 px-2 text-[11px] font-semibold uppercase tracking-wide text-dim">{t.wizard.groups[g]}</div>
                {STEPS.map((s, i) => ({ s, i }))
                  .filter(({ s }) => s.group === g)
                  .map(({ s, i }) => {
                    const state = i === idx ? "current" : w.done.includes(s.id) ? "done" : w.skipped.includes(s.id) ? "skipped" : "todo";
                    return (
                      <button key={s.id} onClick={() => go(i)} className={clsx("flex w-full items-center gap-2.5 rounded-lg px-2 py-1.5 text-start transition-colors", i === idx ? "bg-accent-soft" : "hover:bg-raised")} aria-current={i === idx ? "step" : undefined}>
                        <StepIcon state={state} n={i + 1} />
                        <span className={clsx("min-w-0 flex-1 truncate text-[13px]", i === idx ? "font-semibold text-fg" : state === "todo" ? "text-muted" : "text-fg")}>{t.wizard.steps[s.id]?.t ?? s.id}</span>
                      </button>
                    );
                  })}
              </div>
            ))}
          </aside>
          {/* the step */}
          <div className="flex min-w-0 flex-1 flex-col">
            <div ref={mainRef} className="min-h-0 flex-1 overflow-y-auto">
              <div className="mx-auto max-w-[980px] px-6 py-5">
                <div className="mb-1 flex items-center gap-2 text-[12px] text-dim">
                  <CircleDot className="size-3.5 text-accent" />
                  {fill(t.wizard.stepOf, { n: f.int(idx + 1), total: f.int(STEPS.length) })} · {t.wizard.groups[def.group]}
                  {w.done.includes(def.id) && <Badge tone="ok">{t.wizard.doneBadge}</Badge>}
                  {w.skipped.includes(def.id) && <Badge tone="warn">{t.wizard.skippedBadge}</Badge>}
                </div>
                <h2 className="text-[22px] font-bold leading-tight">{stepText?.t}</h2>
                <p className="mt-1 max-w-3xl text-[13.5px] text-muted">{stepText && <BidiText text={stepText.d} />}</p>
                {art && <div key={def.id} className="enter mt-4 h-[220px] overflow-hidden rounded-2xl border border-line bg-card md:h-[250px]">{art}</div>}
                <div key={`${def.id}-body`} className="enter mt-4">
                  {props && def.id === "carrier" && <CarrierStep {...props} />}
                  {props && def.id === "kit" && <KitStep {...props} />}
                  {props && def.id === "recovery" && <RecoveryStep {...props} />}
                  {props && def.id === "identity" && <IdentityStep {...props} />}
                  {props && def.id === "flash" && <FlashStep {...props} />}
                  {props && def.id === "firstboot" && <FirstBootStep {...props} />}
                  {props && def.id === "camera_driver" && <CameraDriverStep {...props} />}
                  {props && def.id === "software" && <SoftwareStep {...props} />}
                  {props && def.id === "services" && <ServicesStep {...props} />}
                  {props && def.id === "config" && <ConfigStep {...props} />}
                  {props && def.id === "dem" && <DemStep {...props} />}
                  {props && def.id === "maps" && <MapsStep {...props} />}
                  {props && def.id === "camera" && <CameraStep {...props} />}
                  {props && def.id === "summary" && <SummaryStep {...props} stepTitle={stepTitle} />}
                </div>
              </div>
            </div>
            {/* back, skip, next */}
            <footer className="flex shrink-0 flex-wrap items-center gap-2 border-t border-line bg-panel px-6 py-3">
              <Button variant="ghost" disabled={idx === 0} icon={i18n.dir === "rtl" ? <ArrowRight className="size-4" /> : <ArrowLeft className="size-4" />} onClick={() => go(idx - 1)}>
                {t.wizard.back}
              </Button>
              <div className="flex-1" />
              {ok && w.done.includes(def.id) === false && def.id !== "summary" && <span className="text-[12.5px] text-ok">{t.wizard.checkPassed}</span>}
              {!ok && def.override && (
                <label className="flex items-center gap-2 text-[12.5px] text-muted" title={t.wizard.overrideHint}>
                  <input type="checkbox" checked={manual} onChange={(e) => setManual(e.target.checked)} />
                  {t.wizard.override}
                </label>
              )}
              {def.skip && !ok && (
                <Button variant="ghost" icon={<SkipForward className="size-4" />} onClick={skip}>
                  {t.wizard.skip}
                </Button>
              )}
              <Button variant="primary" disabled={!canNext} icon={def.id === "summary" ? <Check className="size-4" /> : i18n.dir === "rtl" ? <ArrowLeft className="size-4" /> : <ArrowRight className="size-4" />} onClick={next}>
                {def.id === "summary" ? t.wizard.finish : t.wizard.next}
              </Button>
            </footer>
          </div>
        </div>
      )}
    </div>
  );
}

/** While a page is used for a wizard step: a way back. */
export function WizardResumeChip() {
  const { t } = useI18n();
  const wiz = useStore((s) => s.wizard);
  const restore = useStore((s) => s.restoreWizard);
  if (!wiz?.minimized) return null;
  return (
    <button onClick={restore} className="enter fixed bottom-4 start-1/2 z-[56] flex -translate-x-1/2 items-center gap-2 rounded-full border border-accent/50 bg-card px-4 py-2 text-[13px] font-semibold text-accent shadow-2xl hover:bg-accent-soft rtl:translate-x-1/2">
      <Undo2 className="size-4" />
      {t.wizard.backToWizard}
    </button>
  );
}

/** The button that opens the wizard. */
export function WizardButton({ variant = "secondary", size = "md" }: { variant?: "primary" | "secondary" | "ghost"; size?: "sm" | "md" }) {
  const { t } = useI18n();
  const open = useStore((s) => s.openWizard);
  return (
    <Button variant={variant} size={size} icon={<Rocket className={size === "sm" ? "size-3.5" : "size-4"} />} onClick={() => open(null)}>
      {t.wizard.entry}
    </Button>
  );
}
