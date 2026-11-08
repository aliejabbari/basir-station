import { useMemo } from "react";

import { useStore } from "../lib/store";
import { fill, makeFmt, type Fmt, type Lang } from "../lib/format";
import type { Check, PlanNote, VerdictNote, Warning } from "../lib/types";
import { en, enWarnings } from "./en";
import { fa, faWarnings, type Dict } from "./fa";

export type { Lang };

const DICTS: Record<Lang, Dict> = { fa, en };
const WARN: Record<Lang, Record<string, { t: string; d?: string; h?: string }>> = { fa: faWarnings, en: enWarnings };

export interface I18n {
  lang: Lang;
  dir: "rtl" | "ltr";
  t: Dict;
  f: Fmt;
  fill: typeof fill;
  warning(w: Warning): { title: string; detail: string; hint: string };
  error(code: string): { title: string; hint: string };
  planNote(n: PlanNote): string;
  /** One line about a readiness check, from its id, state and numbers. */
  checkText(c: Check): string;
  /** The row name of a readiness check; the autopilot rows follow the protocol (`params.protocol`). */
  checkTitle(id: string, params?: Record<string, unknown>): string;
  verdictNote(n: VerdictNote): string;
}

function paramText(name: string, v: unknown, f: Fmt, lang: Lang): string {
  if (v == null) return "—";
  if (Array.isArray(v)) {
    const items = v.map((x) => paramText(name, x, f, lang));
    return items.slice(0, 8).join(lang === "fa" ? "، " : ", ") + (items.length > 8 ? " …" : "");
  }
  if (typeof v === "number") {
    if (["avail", "total", "bytes"].includes(name)) return f.bytes(v);
    if (name === "skew_s") return f.skew(v);
    if (name === "board_unix") return f.date(v);
    if (name === "temp_c") return f.temp(v);
    if (["pid", "pids", "port"].includes(name)) return String(v);
    if (name.endsWith("_s")) return f.duration(v);
    if (["packets", "frames", "rows", "images", "n", "count", "restarts"].includes(name)) return f.int(v);
    if (name === "pct" || name === "worst") return f.num(v, 0);
    return f.num(v, 1);
  }
  if (typeof v === "boolean") return v ? "✓" : "✗";
  return String(v);
}

function paramsOf(p: Record<string, unknown>, f: Fmt, lang: Lang): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(p)) out[k] = paramText(k, v, f, lang);
  return out;
}

export function makeI18n(lang: Lang, persianDigits: boolean): I18n {
  const t = DICTS[lang];
  const f = makeFmt(lang, persianDigits);
  const baseName = (p: unknown) => (typeof p === "string" ? p.split("/").pop() ?? p : "—");
  return {
    lang,
    dir: lang === "fa" ? "rtl" : "ltr",
    t,
    f,
    fill,
    warning(w) {
      const tpl = WARN[lang][w.code] ?? WARN.en[w.code] ?? { t: w.code };
      const params = paramsOf(w.params, f, lang);
      return { title: fill(tpl.t, params), detail: tpl.d ? fill(tpl.d, params) : "", hint: tpl.h ? fill(tpl.h, params) : "" };
    },
    error(code) {
      return t.errors[code] ?? t.errors.other;
    },
    planNote(n) {
      return fill(t.actions.notes[n.code] ?? n.code, paramsOf(n.params, f, lang));
    },
    checkTitle(id, params) {
      const poori = params?.protocol === "poori" ? t.checkTitle[`${id}_poori`] : undefined;
      return poori ?? t.checkTitle[id] ?? id;
    },
    checkText(c) {
      const p = c.params;
      let key = `${c.id}.${c.state}`;
      if (c.id === "service" && p.installed === false) key = p.logger ? "service.logger" : "service.missing";
      if (c.id === "mohajer" && c.state === "warn" && p.silent) key = "mohajer.silent";
      if (c.id === "mohajer" && p.protocol === "poori") key = key.replace(/^mohajer\./, "mohajer_poori.");
      if (c.id === "recording" && c.state === "ok") key = p.mode === "dataset" ? "recording.dataset" : "recording.camera";
      if (c.id === "clock" && c.state === "warn" && p.reset) key = "clock.reset";
      if (c.id === "configs") key = !p.flight ? "configs.no_flight" : Number(p.extras ?? 0) > 0 ? "configs.warn" : !p.hil ? "configs.no_hil" : "configs.ok";
      if (c.id === "config" && (c.state === "ok" || c.state === "warn")) {
        const mode = p.mode === "camera" ? t.check["config.camera"] : p.mode === "dataset" ? t.check["config.dataset"] : "";
        const label = typeof p.label === "string" ? p.label : "";
        const base = fill(t.check[key] ?? key, paramsOf({ name: p.name }, f, lang));
        return [base, label, mode].filter(Boolean).join(" · ");
      }
      if (c.id === "software" && c.state === "unknown") return t.check["software.unknown"];
      const tpl = t.check[key] ?? t.check[`${c.id}.ok`] ?? key;
      return fill(tpl, paramsOf({ ...p, commit: p.commit ?? "—", port: baseName(p.port) === "—" ? "—" : p.port }, f, lang));
    },
    verdictNote(n) {
      return fill(t.recordings.notes[n.code] ?? n.code, paramsOf(n.params, f, lang));
    },
  };
}

export function useI18n(): I18n {
  const lang = useStore((s) => s.lang);
  return useMemo(() => makeI18n(lang, true), [lang]);
}
