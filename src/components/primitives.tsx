import clsx from "clsx";
import { Loader2 } from "lucide-react";
import type { ButtonHTMLAttributes, ReactNode } from "react";

// The station's look without its dictionaries: buttons, cards, badges and Persian-safe text. Both editions use
// these; nothing here reads the full app's strings or store, so the field edition's bundle carries only this.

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

export function Skeleton({ className }: { className?: string }) {
  return <div className={clsx("skeleton", className)} />;
}

// ───────────────────────────── text bits ─────────────────────────────

export type Tone = "neutral" | "accent" | "ok" | "warn" | "crit" | "info";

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

