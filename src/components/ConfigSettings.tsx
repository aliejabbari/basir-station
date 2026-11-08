import clsx from "clsx";
import { AlertOctagon, AlertTriangle, CheckCircle2, ClipboardList, Info, Loader2, Lock, RotateCcw, RotateCw, Undo2, Wrench } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { CheckLevel, ConfigSettings, ConfigSummary, HeaderUart, KeyChange, Setting, SettingOpt, SettingsCheck } from "../lib/types";
import { Badge, BidiText, Button, inputCls, Mono, Segmented, Switch } from "./ui";

type Draft = Record<string, string>;

const truthy = (v: string | undefined) => ["true", "1", "yes", "on"].includes((v ?? "").trim().toLowerCase());

function paramStrings(p: Record<string, unknown>, sep: string, num: (n: number) => string): Record<string, string> {
  const one = (v: unknown) => (typeof v === "number" ? num(v) : v == null ? "—" : String(v));
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(p)) out[k] = Array.isArray(v) ? v.map(one).join(sep) : one(v);
  return out;
}

function LevelIcon({ level, className }: { level: CheckLevel; className?: string }) {
  if (level === "crit") return <AlertOctagon className={clsx("size-4 shrink-0 text-crit", className)} />;
  if (level === "warn") return <AlertTriangle className={clsx("size-4 shrink-0 text-warn", className)} />;
  return <Info className={clsx("size-4 shrink-0 text-info", className)} />;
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
    if (o.value === s.value) bits.push(`· ${t.settings.current}`);
    return bits.join(" ");
  };
  return (
    <div className="space-y-1.5">
      <select
        className={clsx(inputCls, "mono h-8 text-[12.5px]")}
        dir="ltr"
        disabled={disabled}
        value={other ? "\u0000other" : value}
        onChange={(e) => {
          if (e.target.value === "\u0000other") {
            setOther(true);
            return;
          }
          setOther(false);
          onChange(e.target.value, options.find((o) => o.value === e.target.value));
        }}
      >
        {value === "" && !other && <option value="">—</option>}
        {options.map((o) => (
          <option key={o.value} value={o.value}>
            {label(o)}
          </option>
        ))}
        <option value={"\u0000other"}>{t.settings.otherPath}</option>
      </select>
      {other && (
        <input className={clsx(inputCls, "mono h-8 text-[12.5px]")} dir="ltr" disabled={disabled} value={value} placeholder={s.kind.type === "path" && s.kind.what === "serial" ? "/dev/tty…" : t.settings.pathPh} onChange={(e) => onChange(e.target.value)} />
      )}
    </div>
  );
}

/** The autopilot's port: not a choice, the board's 40-pin header UART (or why it is not known). */
function HeaderPortField({ s, header }: { s: Setting; header: HeaderUart | undefined }) {
  const { t, fill } = useI18n();
  if (s.kind.type !== "header_port") return null;
  const k = s.kind;
  const why = fill(t.ux.port.reasons[k.reason] ?? k.reason, { controller: k.controller ?? "—" });
  return (
    <div className="space-y-1">
      {k.port ? (
        <div className="flex flex-wrap items-center gap-2">
          <Mono className="text-[13px] font-semibold">{k.port}</Mono>
          <Badge tone="accent">
            <Lock className="size-3" />
            {t.ux.port.fixed}
          </Badge>
          {header?.pins && k.controller && (
            <span className="text-[11.5px] text-dim">
              <BidiText text={fill(t.ux.port.pins, { pins: header.pins, controller: k.controller })} />
            </span>
          )}
        </div>
      ) : (
        <p className="text-[12.5px] text-warn">
          <BidiText text={`${t.ux.port.unknown} (${why})`} />
        </p>
      )}
      {s.value && s.value !== k.port && (
        <p className="text-[11.5px] text-dim">
          <BidiText text={fill(t.ux.port.inConfig, { value: s.value })} />
        </p>
      )}
    </div>
  );
}

function Field({
  s,
  value,
  changed,
  inactive,
  checks,
  error,
  build,
  header,
  onChange,
  onUndo,
}: {
  s: Setting;
  value: string;
  changed: boolean;
  inactive: string | null;
  checks: SettingsCheck[];
  error: string | null;
  build: string | null;
  header?: HeaderUart;
  onChange: (v: string, opt?: SettingOpt) => void;
  onUndo: () => void;
}) {
  const { t, f, fill, lang } = useI18n();
  const sep = lang === "fa" ? "، " : ", ";
  const num = (n: number) => f.num(n, 4);
  const tx = t.settings.fields[s.id] ?? { label: s.id, help: "" };
  const label = fill(tx.label, s.params);
  const help = fill(tx.help, s.params);
  const disabled = s.disabled != null;
  const k = s.kind;
  let input: React.ReactNode;
  if (k.type === "bool") {
    input = <Switch checked={truthy(value)} onChange={(v) => !disabled && onChange(v ? "true" : "false")} label={truthy(value) ? t.settings.on : t.settings.off} />;
  } else if (k.type === "choice") {
    input =
      k.options.length <= 3 ? (
        <Segmented value={value} onChange={(v) => !disabled && onChange(v)} options={k.options.map((o) => ({ value: o.value, label: t.settings.options[o.label ?? ""] ?? o.value }))} />
      ) : (
        <select className={clsx(inputCls, "h-8 max-w-xs text-[12.5px]")} disabled={disabled} value={value} onChange={(e) => onChange(e.target.value)}>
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
      <div className="flex flex-wrap items-center gap-2">
        <input
          type="number"
          dir="ltr"
          className={clsx(inputCls, "mono h-8 !w-36 text-[12.5px]", error && "border-crit")}
          disabled={disabled}
          min={k.min}
          max={k.max}
          step={k.step}
          value={value}
          onChange={(e) => onChange(e.target.value)}
        />
        {k.unit && <span className="text-[12px] text-muted">{t.settings.units[k.unit] ?? k.unit}</span>}
        <span className="whitespace-nowrap text-[11.5px] text-dim">{fill(t.settings.range, { min: f.num(k.min, 4), max: f.num(k.max, 4) })}</span>
      </div>
    );
  } else if (k.type === "header_port") {
    input = <HeaderPortField s={s} header={header} />;
  } else {
    input = <PathField s={s} value={value} onChange={onChange} disabled={disabled} />;
  }
  return (
    <div
      className={clsx(
        "rounded-lg border px-3 py-2.5 transition-colors",
        changed ? "border-accent/50 bg-accent-soft/40" : "border-line/70",
        (disabled || inactive) && !changed && "opacity-60",
      )}
      data-setting={s.key}
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-[13px] font-medium">{label}</span>
        <bdi className="mono text-[11px] text-dim" dir="ltr">
          {s.key}
        </bdi>
        {changed && (
          <span className="inline-flex items-center gap-1 rounded-md bg-accent-soft px-1.5 py-0.5 text-[11px] font-medium text-accent">
            {t.settings.changed}
            <button type="button" className="hover:text-fg" title={t.settings.undo} aria-label={t.settings.undo} onClick={onUndo}>
              <Undo2 className="size-3" />
            </button>
          </span>
        )}
        {s.validated && <span className="rounded-md bg-ok-soft px-1.5 py-0.5 text-[11px] text-ok">{fill(t.settings.validated, { value: s.validated })}</span>}
      </div>
      {help && <p className="mt-0.5 text-[12px] leading-5 text-muted">{help}</p>}
      <div className="mt-2">{input}</div>
      {disabled && (
        <p className="mt-1.5 text-[12px] text-warn">
          <BidiText text={fill(t.settings.disabled[s.disabled ?? ""] ?? s.disabled ?? "", { build: build ?? "—" })} />
        </p>
      )}
      {!disabled && inactive && <p className="mt-1.5 text-[12px] text-dim">{inactive}</p>}
      {!s.in_file && !changed && !disabled && k.type !== "header_port" && (
        <p className="mt-1 text-[11.5px] text-dim">
          <BidiText text={fill(t.settings.notInFile, { value: s.default === "" ? "—" : s.default })} />
        </p>
      )}
      {error && <p className="mt-1.5 text-[12px] text-crit">{error}</p>}
      {checks.map((c, i) => (
        <p key={i} className="mt-1.5 flex items-start gap-1.5 text-[12px]">
          <LevelIcon level={c.level} className="mt-0.5 size-3.5" />
          <BidiText text={fill(t.settings.checks[c.code] ?? c.code, paramStrings(c.params, sep, num))} />
        </p>
      ))}
    </div>
  );
}

/** The config card's settings tab: the settings that matter, from choices, sent as one plan. */
export function ConfigSettingsForm({ boardKey, summary }: { boardKey: string; summary: ConfigSummary }) {
  const { t, f, fill, lang } = useI18n();
  const sep = lang === "fa" ? "، " : ", ";
  const num = useCallback((n: number) => f.num(n, 4), [f]);
  const requestAction = useStore((st) => st.requestAction);
  const [base, setBase] = useState<ConfigSettings | null>(null);
  const [checked, setChecked] = useState<ConfigSettings | null>(null);
  const [draft, setDraft] = useState<Draft>({});
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState<string | null>(null);
  const [written, setWritten] = useState<{ config: string; active: boolean } | null>(null);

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
      <div className="flex items-center gap-2 py-6 text-[13px] text-muted">
        <Loader2 className="size-4 animate-spin" />
        {t.settings.loading}
      </div>
    );
  if (!base) return <div className="rounded-lg border border-dashed border-line p-6 text-[13px] text-muted">{failed ?? t.settings.none}</div>;

  const checks = checked?.checks ?? base.checks;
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
  const fieldChecks = (key: string) => checks.filter((c) => c.keys[0] === key);

  return (
    <div className="space-y-3">
      <p className="text-[12.5px] leading-6 text-muted">{t.settings.intro}</p>
      {!base.binary_scanned && <p className="text-[12px] text-dim">{t.settings.notScanned}</p>}
      {api.kind === "browser" && <p className="text-[12px] text-dim">{t.settings.demo}</p>}
      <div className="rounded-lg border border-line bg-raised/40 p-3">
        <div className="mb-1.5 flex items-center gap-2 text-[12.5px] font-semibold text-muted">
          <ClipboardList className="size-4" />
          {t.settings.checksTitle}
        </div>
        {checks.length === 0 ? (
          <div className="flex items-center gap-1.5 text-[12.5px] text-ok">
            <CheckCircle2 className="size-4" />
            {t.settings.allGood}
          </div>
        ) : (
          <ul className="space-y-1">
            {checks.map((c, i) => (
              <li key={i} className="flex items-start gap-1.5 text-[12.5px]">
                <LevelIcon level={c.level} className="mt-0.5" />
                <BidiText text={fill(t.settings.checks[c.code] ?? c.code, paramStrings(c.params, sep, num))} />
              </li>
            ))}
          </ul>
        )}
      </div>

      {changes.length === 0 && linkFix.length > 0 && (
        <div className="rounded-lg border border-warn/35 bg-warn-soft px-3 py-2.5 text-[12.5px]">
          <div className="flex items-start gap-2">
            <AlertTriangle className="mt-0.5 size-4 shrink-0 text-warn" />
            <div className="min-w-0 flex-1">
              <div className="font-medium">{t.ux.port.mismatch}</div>
              <ul className="mt-1 space-y-0.5" dir="ltr">
                {linkFix.map((c) => (
                  <li key={c.key}>
                    <Mono>{`${c.key} = ${c.value}`}</Mono>
                  </li>
                ))}
              </ul>
              <div className="mt-1 text-[11.5px] text-dim">{t.ux.port.speed}</div>
            </div>
            <Button size="sm" variant="primary" icon={<Wrench className="size-3.5" />} onClick={fixLink}>
              {t.ux.port.fix}
            </Button>
          </div>
        </div>
      )}

      <div className="grid gap-3 xl:grid-cols-2">
        {base.groups.map((g) => (
          <section key={g.id} className="min-w-0 rounded-xl border border-line bg-card">
            <header className="border-b border-line px-3 py-2 text-[13px] font-semibold">{t.settings.groups[g.id] ?? g.id}</header>
            <div className="space-y-2 p-3">
              {g.settings.map((s) => {
                const v = valueOf(s.key);
                const opt = s.kind.type === "path" ? s.kind.options.find((o) => o.value === v) : undefined;
                const companions = draft[s.key] !== undefined && opt ? Object.keys(opt.with) : [];
                return (
                  <div key={s.key}>
                    <Field
                      s={s}
                      value={v}
                      changed={draft[s.key] !== undefined && draft[s.key] !== s.value}
                      inactive={inactive(s)}
                      checks={fieldChecks(s.key)}
                      error={errors.get(s.key) ?? null}
                      build={base.build}
                      header={base.header_uart}
                      onChange={(nv, o) => set(s.key, nv, o)}
                      onUndo={() => undo(s.key)}
                    />
                    {companions.length > 0 && (
                      <p className="mt-1 px-1 text-[11.5px] text-dim">
                        <BidiText text={fill(t.settings.alsoSets, { keys: companions.join(sep) })} />
                      </p>
                    )}
                  </div>
                );
              })}
            </div>
          </section>
        ))}
      </div>

      <div className="sticky bottom-0 z-10 rounded-xl border border-line bg-card/95 p-3 shadow-lg backdrop-blur">
        {written && (
          <div className="mb-3 flex flex-wrap items-center gap-3 rounded-lg border border-accent/35 bg-accent-soft px-3 py-2.5 text-[13px]">
            <CheckCircle2 className="size-4 text-accent" />
            <span className="min-w-0 flex-1">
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
          </div>
        )}
        <div className="mb-2 flex flex-wrap items-center gap-2 text-[12.5px] font-semibold text-muted">
          {t.settings.summaryTitle}
          {changes.length > 0 && <span className="rounded-md bg-accent-soft px-1.5 py-0.5 text-[11.5px] text-accent">{fill(t.settings.summaryCount, { n: f.int(changes.length) })}</span>}
        </div>
        {changes.length === 0 ? (
          <p className="text-[12.5px] text-dim">{t.settings.summaryEmpty}</p>
        ) : (
          <ul className="max-h-24 space-y-0.5 overflow-auto text-[12px]" dir="ltr">
            {changes.map((c) => {
              const s = byKey.get(c.key);
              return (
                <li key={c.key} className={clsx("flex flex-wrap items-center gap-1.5", errors.has(c.key) && "text-crit")}>
                  <Mono>{c.key}</Mono>
                  <span className="text-dim line-through">{(s ? s.value : summary.kv?.[c.key]) || "—"}</span>
                  <span className="text-dim">→</span>
                  <span className="mono font-semibold">{c.value || "—"}</span>
                </li>
              );
            })}
          </ul>
        )}
        {changes.length > 0 && linkFix.length > 0 && (
          <div className="mt-2 text-[12px] text-muted">
            {t.ux.port.also}{" "}
            <bdi className="mono" dir="ltr">
              {linkFix.map((c) => `${c.key} = ${c.value}`).join(" · ")}
            </bdi>
          </div>
        )}
        {errors.size > 0 && <p className="mt-2 text-[12px] text-crit">{t.settings.errorsFirst}</p>}
        <div className="mt-2 flex flex-wrap justify-end gap-2">
          <Button size="sm" variant="ghost" icon={<RotateCcw className="size-3.5" />} disabled={changes.length === 0} onClick={() => setDraft({})}>
            {t.settings.resetAll}
          </Button>
          <Button size="sm" variant="primary" disabled={blocked} onClick={plan} icon={<ClipboardList className="size-3.5" />}>
            {t.settings.plan}
          </Button>
        </div>
      </div>
    </div>
  );
}
