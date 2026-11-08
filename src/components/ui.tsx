import clsx from "clsx";
import { AlertOctagon, AlertTriangle, Check, Copy, Info, Loader2, X } from "lucide-react";
import { useEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";

import { useI18n } from "../i18n";
import type { Severity } from "../lib/types";

// ───────────────────────────── buttons ─────────────────────────────

type Variant = "primary" | "secondary" | "ghost" | "danger";

export function Button({
  variant = "secondary",
  size = "md",
  busy,
  icon,
  children,
  className,
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; size?: "sm" | "md"; busy?: boolean; icon?: ReactNode }) {
  return (
    <button
      {...rest}
      disabled={rest.disabled || busy}
      className={clsx(
        "inline-flex items-center justify-center gap-1.5 rounded-lg font-medium transition-colors select-none",
        "disabled:cursor-not-allowed disabled:opacity-50 whitespace-nowrap",
        size === "sm" ? "h-7 px-2.5 text-[12.5px]" : "h-9 px-3.5 text-[13.5px]",
        variant === "primary" && "bg-accent text-accent-fg hover:brightness-110",
        variant === "secondary" && "bg-raised text-fg border border-line hover:border-line-strong",
        variant === "ghost" && "text-muted hover:text-fg hover:bg-raised",
        variant === "danger" && "bg-crit-soft text-crit border border-crit/30 hover:bg-crit/20",
        className,
      )}
    >
      {busy ? <Loader2 className="size-4 animate-spin" /> : icon}
      {children}
    </button>
  );
}

export function IconButton({ label, children, className, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button
      {...rest}
      title={label}
      aria-label={label}
      className={clsx(
        "inline-flex size-8 items-center justify-center rounded-lg text-muted hover:bg-raised hover:text-fg transition-colors",
        "disabled:opacity-40 disabled:cursor-not-allowed",
        className,
      )}
    >
      {children}
    </button>
  );
}

// ───────────────────────────── surfaces ─────────────────────────────

export function Card({
  title,
  icon,
  actions,
  children,
  className,
  pad = true,
}: {
  title?: ReactNode;
  icon?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
  pad?: boolean;
}) {
  return (
    <section className={clsx("min-w-0 rounded-xl border border-line bg-card", className)}>
      {(title || actions) && (
        <header className="flex items-center justify-between gap-3 border-b border-line px-4 py-2.5">
          <h3 className="flex items-center gap-2 text-[13.5px] font-semibold text-fg">
            {icon && <span className="text-muted">{icon}</span>}
            {title}
          </h3>
          {actions && <div className="flex items-center gap-1.5">{actions}</div>}
        </header>
      )}
      <div className={clsx(pad && "p-4")}>{children}</div>
    </section>
  );
}

export function PageHeader({ title, subtitle, actions }: { title: ReactNode; subtitle?: ReactNode; actions?: ReactNode }) {
  return (
    <div className="mb-5 flex flex-wrap items-end justify-between gap-3">
      <div>
        <h1 className="text-[22px] font-bold leading-tight">{title}</h1>
        {subtitle && <p className="mt-1 text-[13px] text-muted">{subtitle}</p>}
      </div>
      {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
    </div>
  );
}

export function EmptyState({ icon, title, hint, action }: { icon?: ReactNode; title: ReactNode; hint?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex flex-col items-center justify-center gap-3 rounded-xl border border-dashed border-line px-6 py-14 text-center">
      {icon && <div className="text-dim">{icon}</div>}
      <div className="text-[15px] font-semibold">{title}</div>
      {hint && <div className="max-w-md text-[13px] text-muted">{hint}</div>}
      {action}
    </div>
  );
}

export function Skeleton({ className }: { className?: string }) {
  return <div className={clsx("skeleton", className)} />;
}

// ───────────────────────────── text bits ─────────────────────────────

type Tone = "neutral" | "accent" | "ok" | "warn" | "crit" | "info";

export function Badge({ tone = "neutral", children, className, title }: { tone?: Tone; children: ReactNode; className?: string; title?: string }) {
  return (
    <span
      title={title}
      className={clsx(
        "inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11.5px] font-medium leading-4 whitespace-nowrap",
        tone === "neutral" && "bg-raised text-muted",
        tone === "accent" && "bg-accent-soft text-accent",
        tone === "ok" && "bg-ok-soft text-ok",
        tone === "warn" && "bg-warn-soft text-warn",
        tone === "crit" && "bg-crit-soft text-crit",
        tone === "info" && "bg-info-soft text-info",
        className,
      )}
    >
      {children}
    </span>
  );
}

export function Dot({ tone, pulse }: { tone: Tone; pulse?: boolean }) {
  return (
    <span
      className={clsx(
        "inline-block size-2 shrink-0 rounded-full",
        pulse && "pulse",
        tone === "ok" && "bg-ok",
        tone === "warn" && "bg-warn",
        tone === "crit" && "bg-crit",
        tone === "info" && "bg-info",
        tone === "accent" && "bg-accent",
        tone === "neutral" && "bg-dim",
      )}
    />
  );
}

export function sevTone(s: Severity | null | undefined): Tone {
  return s === "critical" ? "crit" : s === "warn" ? "warn" : s === "info" ? "info" : "ok";
}

export function SeverityIcon({ s, className }: { s: Severity; className?: string }) {
  const c = clsx("shrink-0", className ?? "size-4");
  if (s === "critical") return <AlertOctagon className={clsx(c, "text-crit")} />;
  if (s === "warn") return <AlertTriangle className={clsx(c, "text-warn")} />;
  return <Info className={clsx(c, "text-info")} />;
}

/** A technical string: LTR, monospace, optional copy button. */
export function Mono({ children, copy, className, title }: { children: string | null | undefined; copy?: boolean; className?: string; title?: string }) {
  const [done, setDone] = useState(false);
  const { t } = useI18n();
  if (!children) return <span className="text-dim">—</span>;
  return (
    <span className={clsx("inline-flex max-w-full items-center gap-1 align-middle", className)} title={title ?? children}>
      <bdi className="mono min-w-0">{children}</bdi>
      {copy && (
        <button
          className="text-dim hover:text-fg"
          title={done ? t.common.copied : t.common.copy}
          onClick={(e) => {
            e.stopPropagation();
            void navigator.clipboard?.writeText(children).then(() => {
              setDone(true);
              window.setTimeout(() => setDone(false), 1400);
            });
          }}
        >
          {done ? <Check className="size-3.5 text-ok" /> : <Copy className="size-3.5" />}
        </button>
      )}
    </span>
  );
}

export function KV({ k, children }: { k: ReactNode; children: ReactNode }) {
  return (
    <div className="flex min-w-0 items-baseline justify-between gap-3 py-1">
      <dt className="shrink-0 text-[12.5px] text-muted">{k}</dt>
      <dd className="min-w-0 text-end text-[13px]">{children}</dd>
    </div>
  );
}

/**
 * Text in which every stretch of non-Persian text that holds a Latin letter (--no-viz,
 * "MOHAJER rx", /home/vns/..., release.json) is isolated left-to-right, so a Persian
 * sentence never scrambles it. Persian digits and punctuation stay in the sentence's flow.
 */
const ARABIC_SCRIPT = /[\u0600-\u06FF\u0750-\u077F\u08A0-\u08FF\uFB50-\uFDFF\uFE70-\uFEFF]/;

export function splitBidi(text: string): { ltr: boolean; s: string }[] {
  const out: { ltr: boolean; s: string }[] = [];
  let i = 0;
  while (i < text.length) {
    let j = i;
    const persian = ARABIC_SCRIPT.test(text[i]);
    while (j < text.length && ARABIC_SCRIPT.test(text[j]) === persian) j++;
    const seg = text.slice(i, j);
    if (!persian && /[A-Za-z]/.test(seg)) {
      // isolate from the first to the last technical character; spaces and sentence
      // punctuation around it (": ", "، ", "." at the end) stay in the Persian flow
      // a full stop opens a technical token only when it is part of it (".tar.zst"), not a sentence's end
      let start = 0;
      while (start < seg.length && !(/[A-Za-z0-9/\-("'[~$_@]/.test(seg[start]) || (seg[start] === "." && start + 1 < seg.length && /[A-Za-z0-9/_]/.test(seg[start + 1])))) start++;
      let end = seg.length;
      while (end > start && !/[A-Za-z0-9/)\]"'_*%…+]/.test(seg[end - 1])) end--;
      if (start > 0) out.push({ ltr: false, s: seg.slice(0, start) });
      out.push({ ltr: true, s: seg.slice(start, end) });
      if (end < seg.length) out.push({ ltr: false, s: seg.slice(end) });
    } else {
      out.push({ ltr: false, s: seg });
    }
    i = j;
  }
  return out;
}

export function BidiText({ text, className }: { text: string; className?: string }) {
  return (
    <span className={className}>
      {splitBidi(text).map((p, k) =>
        p.ltr ? (
          <bdi key={k} dir="ltr">
            {p.s}
          </bdi>
        ) : (
          p.s
        ),
      )}
    </span>
  );
}

// ───────────────────────────── inputs ─────────────────────────────

export function Field({ label, hint, error, children }: { label: ReactNode; hint?: ReactNode; error?: string | null; children: ReactNode }) {
  return (
    <label className="block">
      <span className="mb-1 block text-[12.5px] font-medium text-muted">{label}</span>
      {children}
      {error ? <span className="mt-1 block text-[12px] text-crit">{error}</span> : hint ? <span className="mt-1 block text-[12px] text-dim">{hint}</span> : null}
    </label>
  );
}

export const inputCls =
  "h-9 w-full rounded-lg border border-line bg-raised px-3 text-[13.5px] text-fg placeholder:text-dim outline-none focus:border-accent transition-colors";

export function Switch({ checked, onChange, label }: { checked: boolean; onChange: (v: boolean) => void; label?: ReactNode }) {
  return (
    <button type="button" role="switch" aria-checked={checked} onClick={() => onChange(!checked)} className="inline-flex items-center gap-2 text-[13px] text-muted hover:text-fg">
      <span className={clsx("relative h-5 w-9 rounded-full transition-colors", checked ? "bg-accent" : "bg-line-strong")}>
        <span
          className={clsx(
            "absolute top-0.5 size-4 rounded-full bg-white shadow transition-all",
            checked ? "start-[18px]" : "start-0.5",
          )}
        />
      </span>
      {label}
    </button>
  );
}

export function Segmented<T extends string>({ value, options, onChange }: { value: T; options: { value: T; label: ReactNode; count?: ReactNode }[]; onChange: (v: T) => void }) {
  return (
    <div className="inline-flex flex-wrap gap-1 rounded-lg border border-line bg-raised p-0.5">
      {options.map((o) => (
        <button
          key={o.value}
          onClick={() => onChange(o.value)}
          className={clsx(
            "inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-[12.5px] transition-colors",
            value === o.value ? "bg-card text-fg shadow-sm" : "text-muted hover:text-fg",
          )}
        >
          {o.label}
          {o.count != null && <span className="text-[11px] text-dim">{o.count}</span>}
        </button>
      ))}
    </div>
  );
}

// ───────────────────────────── dialog ─────────────────────────────

/** Open dialogs, innermost last: only the one on top answers Escape. */
const openDialogs: number[] = [];
let dialogSeq = 0;

/**
 * The first focus of a dialog that just opened: a field that asked for it (`autoFocus`, already
 * focused by React), else the first field of its body, else the dialog itself. Never the header's
 * close button: a key pressed then would close the dialog.
 */
export function focusFirst(root: HTMLElement | null) {
  if (!root || root.contains(document.activeElement)) return;
  const body = root.querySelector<HTMLElement>("[data-dialog-body]") ?? root;
  const field = body.querySelector<HTMLElement>("[autofocus],input:not([type=hidden]):not([disabled]),select:not([disabled]),textarea:not([disabled])");
  (field ?? root).focus();
}

export function Dialog({
  open,
  onClose,
  title,
  children,
  footer,
  wide,
  tone,
  z = 50,
}: {
  z?: number;
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  wide?: boolean;
  tone?: "crit";
}) {
  const ref = useRef<HTMLDivElement>(null);
  // The latest onClose, read when Escape is pressed. Callers pass a new function on every render
  // (`onClose={() => setX(null)}`); keeping it out of the effect below means the effect runs once per
  // opening, not on every render of the parent (which re-renders with each board snapshot).
  const closeRef = useRef(onClose);
  useEffect(() => {
    closeRef.current = onClose;
  });
  useEffect(() => {
    if (!open) return;
    const id = ++dialogSeq;
    openDialogs.push(id);
    // Escape closes the dialog on top only (a plan opened from another dialog closes alone)
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && openDialogs[openDialogs.length - 1] === id) closeRef.current();
    };
    window.addEventListener("keydown", onKey);
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    focusFirst(ref.current);
    return () => {
      window.removeEventListener("keydown", onKey);
      openDialogs.splice(openDialogs.indexOf(id), 1);
      // back to where the operator was (the button that opened it), if it is still there
      if (before?.isConnected && (!ref.current || ref.current.contains(document.activeElement) || document.activeElement === document.body)) before.focus();
    };
  }, [open]);
  if (!open) return null;
  return (
    <div className="fixed inset-0 flex items-center justify-center bg-black/55 p-4 backdrop-blur-[2px]" style={{ zIndex: z }} onMouseDown={onClose}>
      <div
        ref={ref}
        role="dialog"
        aria-modal
        tabIndex={-1}
        onMouseDown={(e) => e.stopPropagation()}
        className={clsx(
          "enter flex max-h-[90vh] w-full flex-col rounded-2xl border bg-card shadow-2xl outline-none",
          wide ? "max-w-3xl" : "max-w-lg",
          tone === "crit" ? "border-crit/50" : "border-line",
        )}
      >
        <header className="flex items-center justify-between gap-3 border-b border-line px-5 py-3.5">
          <h2 className={clsx("text-[15px] font-semibold", tone === "crit" && "text-crit")}>{title}</h2>
          <IconButton label="close" onClick={onClose}>
            <X className="size-4" />
          </IconButton>
        </header>
        <div className="overflow-y-auto px-5 py-4" data-dialog-body>
          {children}
        </div>
        {footer && <footer className="flex flex-wrap items-center justify-end gap-2 border-t border-line px-5 py-3">{footer}</footer>}
      </div>
    </div>
  );
}

// ───────────────────────────── table ─────────────────────────────

export function Th({ children, className }: { children?: ReactNode; className?: string }) {
  return <th className={clsx("px-3 py-2 text-start text-[12px] font-medium text-dim", className)}>{children}</th>;
}

export function Td({ children, className, colSpan }: { children?: ReactNode; className?: string; colSpan?: number }) {
  return (
    <td colSpan={colSpan} className={clsx("px-3 py-2 align-middle text-[13px]", className)}>
      {children}
    </td>
  );
}
