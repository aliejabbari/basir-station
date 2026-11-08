import clsx from "clsx";
import { AlertOctagon, AlertTriangle, Camera, CheckCircle2, ChevronDown, ChevronLeft, ChevronRight, HelpCircle, Info, Loader2, Lock, RotateCcw, RotateCw, Undo2, Wrench } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { CheckLevel, ConfigSettings, ConfigSummary, HeaderUart, KeyChange, Setting, SettingOpt, SettingsCheck, SettingsGroup } from "../lib/types";
import { BidiText, Button, Mono, Segmented, Switch } from "./ui";

// The settings form of a config, kept compact: a few collapsible groups (which stay as the operator left them),
// one row per setting (a short label, its control, the explanation a hover or focus away), what is fixed shown
// inline, and the pending changes in one slim bar at the bottom. Every change still goes out as one plan the
// operator reads before anything is written (a backup kept, the serial HIL config written in the same plan).

type Draft = Record<string, string>;

const truthy = (v: string | undefined) => ["true", "1", "yes", "on"].includes((v ?? "").trim().toLowerCase());

/** The groups the operator left open, remembered on this computer. */
const OPEN_KEY = "basir.settings.open";
const DEFAULT_OPEN: SettingsGroup[] = ["link", "camera", "map"];

function readOpen(): Set<string> {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY) ?? "null");
    if (Array.isArray(v)) return new Set(v.filter((x) => typeof x === "string"));
  } catch {
    /* no storage (a private window): the default */
  }
  return new Set(DEFAULT_OPEN);
}

function writeOpen(s: Set<string>) {
  try {
    localStorage.setItem(OPEN_KEY, JSON.stringify([...s]));
  } catch {
    /* not kept: fine */
  }
}

function paramStrings(p: Record<string, unknown>, sep: string, num: (n: number) => string): Record<string, string> {
  const one = (v: unknown) => (typeof v === "number" ? num(v) : v == null ? "—" : String(v));
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(p)) out[k] = Array.isArray(v) ? v.map(one).join(sep) : one(v);
  return out;
}

function LevelIcon({ level, className }: { level: CheckLevel; className?: string }) {
  if (level === "crit") return <AlertOctagon className={clsx("size-3.5 shrink-0 text-crit", className)} />;
  if (level === "warn") return <AlertTriangle className={clsx("size-3.5 shrink-0 text-warn", className)} />;
  return <Info className={clsx("size-3.5 shrink-0 text-info", className)} />;
}

/** A small icon whose text shows on hover or keyboard focus. */
function Tip({ children, icon, label }: { children: React.ReactNode; icon: React.ReactNode; label: string }) {
  return (
    <span className="group/tip relative inline-flex shrink-0">
      <button type="button" className="inline-flex rounded text-dim outline-none hover:text-fg focus-visible:text-fg focus-visible:ring-1 focus-visible:ring-accent" aria-label={label}>
        {icon}
      </button>
      <span
        role="tooltip"
        className="pointer-events-none invisible absolute bottom-full start-0 z-40 mb-1.5 w-max max-w-[22rem] rounded-md border border-line-strong bg-panel px-2.5 py-1.5 text-[12px] leading-relaxed text-fg opacity-0 shadow-xl transition-opacity group-hover/tip:visible group-hover/tip:opacity-100 group-focus-within/tip:visible group-focus-within/tip:opacity-100"
      >
        {children}
      </span>
    </span>
  );
}

/** The range check of a number field, as the core makes it, for feedback while typing. */
function localError(s: Setting, v: string): { code: string; params: Record<string, unknown> } | null {
  const k = s.kind;
  if (k.type !== "int" && k.type !== "float") return null;
  const x = Number(v.trim());
  if (v.trim() === "" || !Number.isFinite(x)) return { code: k.type === "int" ? "value.not_int" : "value.not_number", params: {} };
  if (k.type === "int" && !Number.isInteger(x)) return { code: "value.not_int", params: {} };
  if (x < k.min - 1e-12 || x > k.max + 1e-12) return { code: "value.out_of_range", params: { min: k.min, max: k.max } };
  return null;
}

const ctl = "h-8 rounded-md border border-line bg-raised px-2 text-[12.5px] text-fg outline-none transition-colors focus:border-accent disabled:opacity-60";

function PathField({ s, value, onChange, disabled }: { s: Setting; value: string; onChange: (v: string, opt?: SettingOpt) => void; disabled: boolean }) {
  const { t } = useI18n();
  const options = s.kind.type === "path" ? s.kind.options : [];
  const known = options.some((o) => o.value === value);
  const [other, setOther] = useState(!known && value !== "");
  useEffect(() => {
    if (options.some((o) => o.value === value)) setOther(false);
  }, [value, options]);
  const label = (o: SettingOpt) => {
    const bits = [o.value];
    if (o.detail) bits.push(`(${o.detail})`);
    if (o.exists === false) bits.push(`— ${t.settings.missingOnBoard}`);
    return bits.join(" ");
  };
  return (
    <div className="flex min-w-0 flex-1 items-center gap-1.5">
      {other ? (
        <input className={clsx(ctl, "mono min-w-0 flex-1")} dir="ltr" disabled={disabled} value={value} autoFocus placeholder={t.settings.pathPh} onChange={(e) => onChange(e.target.value)} />
      ) : (
        <select
          className={clsx(ctl, "mono min-w-0 flex-1 truncate")}
          dir="ltr"
          disabled={disabled}
          value={value}
          title={value}
          onChange={(e) => {
            if (e.target.value === "\u0000other") {
              setOther(true);
              return;
            }
            onChange(e.target.value, options.find((o) => o.value === e.target.value));
          }}
        >
          {value === "" && <option value="">—</option>}
          {options.map((o) => (
            <option key={o.value} value={o.value}>
              {label(o)}
            </option>
          ))}
          <option value={"\u0000other"}>{t.settings.otherPath}</option>
        </select>
      )}
      {other && known === false && options.length > 0 && (
        <button type="button" className="shrink-0 text-[11.5px] text-dim hover:text-fg" onClick={() => setOther(false)}>
          ▾
        </button>
      )}
    </div>
  );
}

/** The autopilot's port: not a choice, the board's 40-pin header UART (or why it is not known), inline. */
function HeaderPortField({ s, header }: { s: Setting; header: HeaderUart | undefined }) {
  const { t, fill } = useI18n();
  if (s.kind.type !== "header_port") return null;
  const k = s.kind;
  const why = fill(t.ux.port.reasons[k.reason] ?? k.reason, { controller: k.controller ?? "—" });
  if (!k.port) return <span className="truncate text-[12.5px] text-warn" title={why}>{t.ux.port.unknown}</span>;
  return (
    <span className="flex min-w-0 items-center gap-2">
      <Mono className="text-[12.5px] font-semibold">{k.port}</Mono>
      <span className="inline-flex shrink-0 items-center gap-1 rounded bg-accent-soft px-1.5 py-0.5 text-[11px] text-accent">
        <Lock className="size-3" />
        {t.configs.fixedUart}
      </span>
      {header?.pins && k.controller && (
        <span className="hidden truncate text-[11px] text-dim 2xl:inline">
          <BidiText text={fill(t.ux.port.pins, { pins: header.pins, controller: k.controller })} />
        </span>
      )}
      {s.value && s.value !== k.port && (
        <span className="truncate text-[11px] text-dim" title={fill(t.ux.port.inConfig, { value: s.value })}>
          ({s.value})
        </span>
      )}
    </span>
  );
}

function Row({
  s,
  value,
  changed,
  inactive,
  error,
  build,
  header,
  checks,
  onChange,
  onUndo,
}: {
  s: Setting;
  value: string;
  changed: boolean;
  inactive: string | null;
  error: string | null;
  build: string | null;
  header?: HeaderUart;
  checks: { level: CheckLevel; text: string }[];
  onChange: (v: string, opt?: SettingOpt) => void;
  onUndo: () => void;
}) {
  const { t, f, fill } = useI18n();
  const tx = t.settings.fields[s.id] ?? { label: s.id, help: "" };
  const label = fill(tx.label, s.params);
  const help = fill(tx.help, s.params);
  const disabled = s.disabled != null;
  const why = disabled ? fill(t.settings.disabled[s.disabled ?? ""] ?? s.disabled ?? "", { build: build ?? "—" }) : inactive;
  const k = s.kind;
  let input: React.ReactNode;
  if (k.type === "bool") {
    input = <Switch checked={truthy(value)} onChange={(v) => !disabled && onChange(v ? "true" : "false")} label={<span className="text-[12px]">{truthy(value) ? t.settings.on : t.settings.off}</span>} />;
  } else if (k.type === "choice") {
    input =
      k.options.length <= 3 ? (
        <Segmented value={value} onChange={(v) => !disabled && onChange(v)} options={k.options.map((o) => ({ value: o.value, label: t.settings.options[o.label ?? ""] ?? o.value }))} />
      ) : (
        <select className={clsx(ctl, "min-w-0 max-w-[14rem]")} disabled={disabled} value={value} onChange={(e) => onChange(e.target.value)}>
          {!k.options.some((o) => o.value === value) && <option value={value}>{value}</option>}
          {k.options.map((o) => (
            <option key={o.value} value={o.value}>
              {t.settings.options[o.label ?? ""] ?? o.value}
            </option>
          ))}
        </select>
      );
  } else if (k.type === "int" || k.type === "float") {
    input = (
      <span className="flex items-center gap-1.5" title={fill(t.settings.range, { min: f.num(k.min, 4), max: f.num(k.max, 4) })}>
        <input
          type="number"
          dir="ltr"
          className={clsx(ctl, "mono w-28", error && "!border-crit")}
          disabled={disabled}
          min={k.min}
          max={k.max}
          step={k.step}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
        {k.unit && <span className="text-[11.5px] text-dim">{t.settings.units[k.unit] ?? k.unit}</span>}
      </span>
    );
  } else if (k.type === "header_port") {
    input = <HeaderPortField s={s} header={header} />;
  } else {
    input = <PathField s={s} value={value} onChange={onChange} disabled={disabled} />;
  }
  const worst = checks.find((c) => c.level === "crit") ?? checks.find((c) => c.level === "warn") ?? checks[0];
  return (
    <div
      className={clsx("flex min-h-10 min-w-0 items-center gap-3 border-b border-line/40 py-1", (disabled || inactive) && !changed && "opacity-55")}
      data-setting={s.key}
      title={why ?? undefined}
    >
      <div className="flex w-[40%] min-w-0 max-w-[15rem] shrink-0 items-center gap-1.5">
        <span className={clsx("truncate text-[13px]", changed && "font-semibold text-accent")}>{label}</span>
        {help && (
          <Tip icon={<HelpCircle className="size-3.5" />} label={help}>
            <span className="block">{help}</span>
            <span className="mt-1 block font-mono text-[11px] text-dim" dir="ltr">
              {s.key}
              {s.validated ? ` · ${fill(t.settings.validated, { value: s.validated })}` : ""}
            </span>
          </Tip>
        )}
        {worst && (
          <Tip icon={<LevelIcon level={worst.level} />} label={worst.text}>
            {checks.map((c, i) => (
              <span key={i} className="flex items-start gap-1.5">
                <LevelIcon level={c.level} className="mt-0.5" />
                <BidiText text={c.text} />
              </span>
            ))}
          </Tip>
        )}
        {disabled && <Lock className="size-3 shrink-0 text-warn" aria-label={why ?? ""} />}
        {changed && (
          <button type="button" className="shrink-0 text-accent hover:text-fg" title={t.settings.undo} aria-label={t.settings.undo} onClick={onUndo}>
            <Undo2 className="size-3.5" />
          </button>
        )}
      </div>
      <div className="flex min-w-0 flex-1 flex-col items-stretch">
        <div className="flex min-w-0 items-center gap-2">{input}</div>
        {error && <span className="mt-0.5 text-[11.5px] text-crit">{error}</span>}
      </div>
    </div>
  );
}

/** The calibration the config carries: read-only here, written from the camera page. */
function CalibRow({ c }: { c: NonNullable<ConfigSettings["calibration"]> }) {
  const { t, fill } = useI18n();
  const go = useStore((s) => s.go);
  // technical numbers, as the config writes them
  const n = (v: number | null) => (v == null ? "—" : v.toFixed(1));
  return (
    <div className="flex min-h-10 min-w-0 items-center gap-3 border-b border-line/40 py-1" data-setting="calibration">
      <div className="flex w-[40%] max-w-[15rem] shrink-0 items-center gap-1.5">
        <span className="truncate text-[13px]">{t.configs.calibration}</span>
      </div>
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-2 gap-y-0.5 text-[12px]">
        {c.label ? <Mono className="font-semibold text-accent">{c.label}</Mono> : <span className="text-dim">{t.configs.noLabel}</span>}
        {c.date && c.label && !c.label.includes(c.date) && <span className="text-dim">{fill(t.configs.calibrated, { date: c.date })}</span>}
        <bdi className="mono text-muted" dir="ltr">{`cx ${n(c.cx)} · cy ${n(c.cy)} · fx ${n(c.fx)}`}</bdi>
        <button type="button" className="inline-flex items-center gap-1 text-[11.5px] text-dim hover:text-accent" onClick={() => go("camera")}>
          <Camera className="size-3" />
          {t.configs.cameraPage}
        </button>
      </div>
    </div>
  );
}

/** The config card's settings tab: the settings that matter, from choices, sent as one plan. */
export function ConfigSettingsForm({ boardKey, summary }: { boardKey: string; summary: ConfigSummary }) {
  const { t, f, fill, lang, dir } = useI18n();
  const sep = lang === "fa" ? "، " : ", ";
  const num = useCallback((n: number) => f.num(n, 4), [f]);
  const requestAction = useStore((st) => st.requestAction);
  const [base, setBase] = useState<ConfigSettings | null>(null);
  const [checked, setChecked] = useState<ConfigSettings | null>(null);
  const [draft, setDraft] = useState<Draft>({});
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState<string | null>(null);
  const [written, setWritten] = useState<{ config: string; active: boolean } | null>(null);
  const [open, setOpen] = useState<Set<string>>(readOpen);
  const [allNotes, setAllNotes] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setFailed(null);
    try {
      const v = await api.configSettings(boardKey, summary.path, []);
      setBase(v);
      setChecked(v);
      setDraft({});
    } catch (e) {
      setFailed(asError(e).code === "demo.plan" ? t.settings.none : asError(e).message);
      setBase(null);
    } finally {
      setLoading(false);
    }
  }, [boardKey, summary.path, t.settings.none]);

  useEffect(() => {
    setWritten(null);
    void load();
  }, [load]);

  const all = useMemo(() => (base ? base.groups.flatMap((g) => g.settings) : []), [base]);
  const byKey = useMemo(() => new Map(all.map((s) => [s.key, s])), [all]);
  const valueOf = useCallback((key: string) => draft[key] ?? byKey.get(key)?.value ?? "", [draft, byKey]);
  const changes: KeyChange[] = useMemo(
    () => Object.entries(draft).filter(([k, v]) => v !== (byKey.get(k)?.value ?? null)).map(([key, value]) => ({ key, value })),
    [draft, byKey],
  );
  const localErrors = useMemo(() => {
    const out = new Map<string, string>();
    for (const c of changes) {
      const s = byKey.get(c.key);
      const e = s && localError(s, c.value);
      if (e) out.set(c.key, fill(t.settings.errors[e.code] ?? e.code, paramStrings(e.params, sep, num)));
    }
    return out;
  }, [changes, byKey, fill, t.settings.errors, sep, num]);

  // the core re-checks the settings as they would be with the pending changes
  useEffect(() => {
    if (!base) return;
    if (changes.length === 0) {
      setChecked(base);
      return;
    }
    let gone = false;
    const id = window.setTimeout(() => {
      api
        .configSettings(boardKey, summary.path, changes)
        .then((v) => !gone && setChecked(v))
        .catch(() => {});
    }, 300);
    return () => {
      gone = true;
      window.clearTimeout(id);
    };
  }, [changes, base, boardKey, summary.path]);

  const errors = useMemo(() => {
    const out = new Map(localErrors);
    for (const e of checked?.errors ?? []) for (const k of e.keys) if (!out.has(k)) out.set(k, fill(t.settings.errors[e.code] ?? e.code, paramStrings(e.params, sep, num)));
    return out;
  }, [localErrors, checked, fill, t.settings.errors, sep, num]);

  if (loading && !base)
    return (
      <div className="flex items-center gap-2 px-1 py-6 text-[13px] text-muted">
        <Loader2 className="size-4 animate-spin" />
        {t.settings.loading}
      </div>
    );
  if (!base) return <div className="rounded-lg border border-dashed border-line p-4 text-[13px] text-muted">{failed ?? t.settings.none}</div>;

  const checks = checked?.checks ?? base.checks;
  const checkText = (c: SettingsCheck) => fill(t.settings.checks[c.code] ?? c.code, paramStrings(c.params, sep, num));
  const checksOf = (key: string) => checks.filter((c) => c.keys.includes(key)).map((c) => ({ level: c.level, text: checkText(c) }));
  const inactive = (s: Setting): string | null => {
    if (!s.when) return null;
    const on = truthy(valueOf(s.when.key) || (byKey.get(s.when.key)?.default ?? ""));
    if (on === s.when.value) return null;
    const code = s.when.key.startsWith("matcher.") ? "matcher" : `${s.when.key}:${s.when.value}`;
    return t.settings.when[code] ?? null;
  };
  const set = (key: string, v: string, opt?: SettingOpt) =>
    setDraft((d) => {
      const n = { ...d, [key]: v };
      for (const [k2, v2] of Object.entries(opt?.with ?? {})) n[k2] = v2;
      return n;
    });
  const undo = (key: string) =>
    setDraft((d) => {
      const n = { ...d };
      delete n[key];
      return n;
    });
  const toggle = (g: string) =>
    setOpen((cur) => {
      const n = new Set(cur);
      if (n.has(g)) n.delete(g);
      else n.add(g);
      writeOpen(n);
      return n;
    });
  const plan = () => {
    const config = summary.path;
    const active = base.active;
    requestAction(boardKey, { kind: "set_config_values", config, changes, restart: false }, (out) => {
      if (!out.ok) return;
      setWritten({ config: config.split("/").pop() ?? config, active });
      void load();
    });
  };
  const restart = () =>
    requestAction(boardKey, { kind: "service", unit: "basir-hil.service", op: "restart" }, (out) => {
      if (out.ok) setWritten(null);
    });
  const blocked = changes.length === 0 || errors.size > 0;
  // what a write also puts right so the link is on the board's fixed UART (the core adds it to the plan)
  const linkFix = checked?.link_fix ?? [];
  const fixLink = () =>
    requestAction(boardKey, { kind: "set_config_values", config: summary.path, changes: linkFix, restart: false }, (out) => {
      if (!out.ok) return;
      setWritten({ config: summary.path.split("/").pop() ?? summary.path, active: base.active });
      void load();
    });
  const crit = checks.filter((c) => c.level === "crit");
  const warn = checks.filter((c) => c.level === "warn");
  const dsk = new Set(base.data_source_keys ?? []);
  const mirrored = base.mirror_to ? changes.filter((c) => !dsk.has(c.key)).length : 0;
  const hilOnly = base.role === "serial_hil" && changes.some((c) => !dsk.has(c.key));

  return (
    <div className="space-y-2" data-section="settings-form">
      {(crit.length > 0 || warn.length > 0) && (
        <div className="rounded-lg border border-line bg-raised/40 px-3 py-1.5 text-[12.5px]" data-section="checks">
          <ul className="space-y-0.5">
            {[...crit, ...(allNotes ? warn : [])].map((c) => (
              <li key={`${c.code}:${c.keys.join(",")}`} className="flex items-start gap-1.5">
                <LevelIcon level={c.level} className="mt-0.5" />
                <BidiText text={checkText(c)} />
              </li>
            ))}
          </ul>
          {warn.length > 0 && (
            <button type="button" className="mt-0.5 inline-flex items-center gap-1 text-[12px] text-warn hover:text-fg" onClick={() => setAllNotes(!allNotes)} aria-expanded={allNotes}>
              <AlertTriangle className="size-3.5" />
              {fill(t.configs.notes, { n: f.int(warn.length) })}
              <ChevronDown className={clsx("size-3.5 transition-transform", allNotes && "rotate-180")} />
            </button>
          )}
        </div>
      )}

      <div className="overflow-hidden rounded-lg border border-line" data-section="groups">
        {base.groups.map((g) => {
          const isOpen = open.has(g.id);
          const changedHere = g.settings.filter((s) => draft[s.key] !== undefined && draft[s.key] !== s.value).length;
          const flagged = g.settings.flatMap((s) => checks.filter((c) => c.level !== "info" && c.keys.includes(s.key)));
          const level: CheckLevel | null = flagged.some((c) => c.level === "crit") ? "crit" : flagged.length ? "warn" : null;
          return (
            <section key={g.id} className="border-b border-line last:border-b-0" data-group={g.id}>
              <button type="button" className="flex h-9 w-full items-center gap-2 bg-raised/40 px-3 text-start text-[13px] font-semibold hover:bg-raised" onClick={() => toggle(g.id)} aria-expanded={isOpen}>
                {isOpen ? <ChevronDown className="size-4 text-dim" /> : dir === "rtl" ? <ChevronLeft className="size-4 text-dim" /> : <ChevronRight className="size-4 text-dim" />}
                <span>{t.settings.groups[g.id] ?? g.id}</span>
                <span className="text-[11.5px] font-normal text-dim">{f.int(g.settings.length)}</span>
                {level && <LevelIcon level={level} />}
                {changedHere > 0 && <span className="rounded bg-accent-soft px-1.5 text-[11px] font-medium text-accent">{fill(t.configs.pending, { n: f.int(changedHere) })}</span>}
              </button>
              {isOpen && (
                <div className="grid grid-cols-1 gap-x-8 px-3 pb-1 xl:grid-cols-2">
                  {g.id === "camera" && base.calibration && (base.calibration.cx != null || base.calibration.label) && <CalibRow c={base.calibration} />}
                  {g.settings.map((s) => (
                    <Row
                      key={s.key}
                      s={s}
                      value={valueOf(s.key)}
                      changed={draft[s.key] !== undefined && draft[s.key] !== s.value}
                      inactive={inactive(s)}
                      error={errors.get(s.key) ?? null}
                      build={base.build}
                      header={base.header_uart}
                      checks={checksOf(s.key)}
                      onChange={(nv, o) => set(s.key, nv, o)}
                      onUndo={() => undo(s.key)}
                    />
                  ))}
                </div>
              )}
            </section>
          );
        })}
      </div>

      {changes.length === 0 && !written && linkFix.length > 0 && (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border border-warn/35 bg-warn-soft px-3 py-1.5 text-[12.5px]" data-section="link-fix">
          <AlertTriangle className="size-4 shrink-0 text-warn" />
          <span className="min-w-0 flex-1 truncate" title={linkFix.map((c) => `${c.key} = ${c.value}`).join("\n")}>
            {t.ux.port.mismatch} <bdi className="mono" dir="ltr">{linkFix.map((c) => `${c.key} = ${c.value}`).join(" · ")}</bdi>
          </span>
          <Button size="sm" variant="primary" icon={<Wrench className="size-3.5" />} onClick={fixLink}>
            {t.ux.port.fix}
          </Button>
        </div>
      )}

      {(changes.length > 0 || written) && (
        <div className="sticky bottom-0 z-20 flex flex-wrap items-center gap-x-3 gap-y-1 rounded-lg border border-accent/40 bg-card/95 px-3 py-1.5 shadow-lg backdrop-blur" data-section="pending">
          {written && changes.length === 0 ? (
            <>
              <CheckCircle2 className="size-4 shrink-0 text-accent" />
              <span className="min-w-0 flex-1 text-[12.5px]">
                <BidiText text={fill(written.active ? t.settings.restartOffer : t.settings.written, { config: written.config })} />
              </span>
              {written.active && (
                <Button size="sm" variant="primary" icon={<RotateCw className="size-3.5" />} onClick={restart}>
                  {t.settings.restartNow}
                </Button>
              )}
              <Button size="sm" variant="ghost" onClick={() => setWritten(null)}>
                {t.settings.later}
              </Button>
            </>
          ) : (
            <>
              <span className="size-2 shrink-0 rounded-full bg-accent" />
              <span className="text-[12.5px] font-semibold" title={changes.map((c) => `${c.key} = ${c.value}`).join("\n")}>
                {fill(t.configs.pending, { n: f.int(changes.length) })}
              </span>
              {mirrored > 0 && base.mirror_to && (
                <span className="min-w-0 truncate text-[12px] text-muted">
                  · <BidiText text={fill(t.configs.alsoTo, { config: base.mirror_to })} />
                </span>
              )}
              {hilOnly && <span className="min-w-0 truncate text-[12px] text-muted">· {t.configs.hilOnly}</span>}
              {linkFix.length > 0 && (
                <span className="min-w-0 truncate text-[12px] text-dim" title={linkFix.map((c) => `${c.key} = ${c.value}`).join("\n")}>
                  · {t.ux.port.also}
                </span>
              )}
              {errors.size > 0 && <span className="text-[12px] text-crit">· {t.settings.errorsFirst}</span>}
              <span className="ms-auto flex items-center gap-1.5">
                <Button size="sm" variant="ghost" icon={<RotateCcw className="size-3.5" />} onClick={() => setDraft({})}>
                  {t.configs.discard}
                </Button>
                <Button size="sm" variant="primary" disabled={blocked} onClick={plan}>
                  {t.configs.review}
                </Button>
              </span>
            </>
          )}
        </div>
      )}
    </div>
  );
}
