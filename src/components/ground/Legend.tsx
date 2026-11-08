import clsx from "clsx";
import { ChevronDown } from "lucide-react";
import { useState } from "react";

import { COLORS } from "./overlay";

export interface LegendLabels {
  input: string;
  camera: string;
  match: string;
  sent: string;
  classical: string;
  search: string;
  vector: string;
}

const H = "rgba(5,9,14,0.75)";

function Glyph({ kind }: { kind: keyof LegendLabels }) {
  const w = 22;
  const h = 14;
  switch (kind) {
    case "input":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <path d="M1 11 L9 7" stroke="rgba(255,255,255,0.65)" strokeWidth="1.3" fill="none" />
          <path d="M16 1 L20.5 12 L16 9.3 L11.5 12 Z" fill={COLORS.input} stroke={H} strokeWidth="1" transform="rotate(25 16 7)" />
        </svg>
      );
    case "camera":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <path d="M3 2.5 L19 1.5 L20 12.5 L2 11.5 Z" fill="rgba(34,211,238,0.12)" stroke={COLORS.camera} strokeWidth="1.4" />
          <path d="M9 7 h4 M11 5 v4" stroke={COLORS.camera} strokeWidth="1.2" />
        </svg>
      );
    case "match":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <circle cx="5" cy="7" r="3.6" fill="none" stroke={COLORS.match} strokeWidth="1.4" />
          <path d="M9 7 H13" stroke={COLORS.match} strokeWidth="1" strokeDasharray="1.5 2" />
          <circle cx="17" cy="7" r="3" fill={COLORS.match} stroke={H} strokeWidth="0.8" />
        </svg>
      );
    case "sent":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <circle cx="11" cy="7" r="6.2" fill="rgba(52,211,153,0.1)" stroke="rgba(52,211,153,0.85)" strokeWidth="1" />
          <rect x="8.2" y="4.2" width="5.6" height="5.6" fill={COLORS.sent} stroke={H} strokeWidth="1" transform="rotate(45 11 7)" />
        </svg>
      );
    case "classical":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <rect x="7.5" y="3.5" width="7" height="7" fill={COLORS.classical} stroke={COLORS.classical} strokeWidth="1.2" />
        </svg>
      );
    case "search":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <rect x="2" y="1.5" width="18" height="11" fill="none" stroke={COLORS.search} strokeWidth="1.2" strokeDasharray="3 2.5" />
        </svg>
      );
    case "vector":
      return (
        <svg width={w} height={h} viewBox="0 0 22 14" aria-hidden>
          <path d="M2 7 H17" stroke="rgba(255,255,255,0.9)" strokeWidth="1.2" strokeDasharray="3.5 3" />
          <rect x="16.2" y="4.2" width="5.6" height="5.6" fill={COLORS.sent} stroke={H} strokeWidth="1" transform="rotate(45 19 7)" />
        </svg>
      );
  }
}

/** The map's symbols, the ones this run can show. */
export function Legend({ labels, show, title }: { labels: LegendLabels; show: (keyof LegendLabels)[]; title: string }) {
  const [open, setOpen] = useState(() => {
    try {
      return localStorage.getItem("basir.gcs.legend") !== "0";
    } catch {
      return true;
    }
  });
  const toggle = () => {
    setOpen(!open);
    try {
      localStorage.setItem("basir.gcs.legend", open ? "0" : "1");
    } catch {
      /* a closed legend is only a preference */
    }
  };
  return (
    <div className="pointer-events-auto rounded-xl border border-white/[0.09] bg-[#0a1017]/[0.82] px-2.5 py-1.5 text-[11.5px] text-muted shadow-[0_6px_24px_rgba(0,0,0,0.3)] backdrop-blur-md" data-legend>
      <button className="flex h-5 w-full items-center gap-1.5 text-dim hover:text-muted" onClick={toggle} aria-expanded={open}>
        <span>{title}</span>
        <ChevronDown className={clsx("ms-auto size-3.5 transition-transform", !open && "rotate-180")} />
      </button>
      {open && (
        <div className="mt-1 grid grid-cols-1 gap-y-0.5">
          {show.map((k) => (
            <div key={k} className="flex h-[18px] items-center gap-2">
              <Glyph kind={k} />
              <span className="whitespace-nowrap">{labels[k]}</span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
