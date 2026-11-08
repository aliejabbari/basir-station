import clsx from "clsx";
import { ChevronDown, ShieldCheck, Wrench } from "lucide-react";
import { useState } from "react";

import { useI18n } from "../i18n";
import type { Action, Tier, Warning } from "../lib/types";
import { BidiText, Button, SeverityIcon } from "./ui";

function PathList({ text }: { text: string }) {
  const items = text.split(/،\s|,\s/).filter(Boolean);
  if (items.length <= 1 || !items.every((s) => s.startsWith("/"))) return <BidiText text={text} />;
  return (
    <ul className="mt-1 space-y-0.5">
      {items.map((p) => (
        <li key={p}>
          <bdi className="mono text-[12px] text-fg/90">{p}</bdi>
        </li>
      ))}
    </ul>
  );
}

function Item({ w, fix, onFix }: { w: Warning; fix?: Action | null; onFix?: (a: Action) => void }) {
  const i18n = useI18n();
  const { title, detail, hint } = i18n.warning(w);
  const [open, setOpen] = useState(w.tier === "blocker");
  const tech = /[/.]/.test(detail) && /[a-z_]{3,}/.test(detail);
  return (
    <li className={clsx("rounded-lg border px-3 py-2.5 transition-colors", w.tier === "blocker" ? "border-crit/35 bg-crit-soft" : w.tier === "attention" ? "border-warn/25 bg-warn-soft/60" : "border-line bg-raised/40")}>
      <div className="flex items-start gap-2.5">
        <button className="flex min-w-0 flex-1 items-start gap-2.5 text-start" onClick={() => setOpen(!open)} aria-expanded={open}>
          <SeverityIcon s={w.tier === "blocker" ? "critical" : w.tier === "attention" ? "warn" : "info"} className="mt-0.5 size-4" />
          <BidiText className="min-w-0 flex-1 text-[13.5px] font-medium leading-6" text={title} />
          <ChevronDown className={clsx("mt-1 size-4 shrink-0 text-dim transition-transform", open && "rotate-180")} />
        </button>
        {fix && onFix && (
          <Button size="sm" icon={<Wrench className="size-3.5" />} onClick={() => onFix(fix)}>
            {i18n.t.actions.fix}
          </Button>
        )}
      </div>
      {open && (detail || hint) && (
        <div className="mt-1.5 space-y-1.5 ps-6.5 text-[12.5px] leading-6 text-muted">
          {detail && (tech ? <div className="text-fg/85"><PathList text={detail} /></div> : <p><BidiText text={detail} /></p>)}
          {hint && (
            <p className="text-fg/80">
              <span className="font-semibold text-accent">{i18n.t.common.hint}: </span>
              <BidiText text={hint} />
            </p>
          )}
        </div>
      )}
    </li>
  );
}

function Group({ title, tone, items, fix, onFix }: { title: string; tone: Tier; items: Warning[]; fix?: (w: Warning) => Action | null; onFix?: (a: Action) => void }) {
  if (!items.length) return null;
  return (
    <section>
      <h3 className={clsx("mb-2 text-[13px] font-semibold", tone === "blocker" ? "text-crit" : tone === "attention" ? "text-warn" : "text-muted")}>{title}</h3>
      <ul className="space-y-2">
        {items.map((w, i) => {
          // keyed by what it is (an index key would reopen or close an item when another one comes or goes)
          const id = `${w.code}-${w.subject ?? ""}`;
          const n = items.slice(0, i).filter((x) => `${x.code}-${x.subject ?? ""}` === id).length;
          return <Item key={`${id}-${n}`} w={w} fix={fix?.(w)} onFix={onFix} />;
        })}
      </ul>
    </section>
  );
}

/** Warnings in three groups: what stops the test, what to look at, and what is only for diagnosis (closed). */
export function WarningList({ warnings, fix, onFix }: { warnings: Warning[]; fix?: (w: Warning) => Action | null; onFix?: (a: Action) => void }) {
  const { t, f, fill } = useI18n();
  const [showInfo, setShowInfo] = useState(false);
  const by = (tier: Tier) => warnings.filter((w) => w.tier === tier);
  const blockers = by("blocker");
  const attention = by("attention");
  const info = by("info");
  if (!blockers.length && !attention.length && !info.length) {
    return (
      <div className="flex items-center gap-3 rounded-lg border border-ok/25 bg-ok-soft px-4 py-3 text-[13.5px] text-ok">
        <ShieldCheck className="size-5" />
        {t.status.allGood}
      </div>
    );
  }
  return (
    <div className="space-y-4">
      <Group title={t.status.blockers} tone="blocker" items={blockers} fix={fix} onFix={onFix} />
      <Group title={t.status.attention} tone="attention" items={attention} fix={fix} onFix={onFix} />
      {info.length > 0 && (
        <div>
          <button className="text-[12.5px] text-muted underline-offset-2 hover:text-fg hover:underline" onClick={() => setShowInfo(!showInfo)}>
            {showInfo ? t.status.hideInfo : fill(t.status.showInfo, { n: f.int(info.length) })}
          </button>
          {showInfo && (
            <div className="mt-3">
              <p className="mb-2 text-[12px] text-dim">{t.status.infoNote}</p>
              <Group title="" tone="info" items={info} fix={fix} onFix={onFix} />
            </div>
          )}
        </div>
      )}
    </div>
  );
}
