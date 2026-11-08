import { Check, Copy, Network, X } from "lucide-react";
import { useState } from "react";

import type { NetStrings } from "../i18n/net";
import { BidiText, IconButton } from "./primitives";

// "No wired port of this computer is on 10.0.0.x, and how to set 10.0.0.1/24": the banner of both editions. It only
// draws what it is given (the interfaces as the core judged them, the platform, the strings), so the field
// edition shows the same banner without the full app's store or dictionaries.

/** The interfaces of this computer, as `discovery::board_net` judged them. */
export interface NetView {
  links: { iface: string; addr: string; prefix: number }[];
  ifaces: { name: string; addrs: string[]; wired: boolean; why_not: string | null }[];
}

/** A wired Ethernet link of this computer has an address on the boards' subnet. */
export function onBoardNet(net: NetView): boolean {
  return net.links.some((n) => /^10\.0\.0\.\d+$/.test(n.addr));
}

const fillList = (tpl: string, list: string) => tpl.replace("{list}", list);

function Command({ text, s }: { text: string; s: NetStrings }) {
  const [done, setDone] = useState(false);
  return (
    <span className="inline-flex max-w-full items-center gap-1 align-middle" title={text}>
      <bdi className="mono min-w-0">{text}</bdi>
      <button
        className="text-dim hover:text-fg"
        title={done ? s.copied : s.copy}
        onClick={(e) => {
          e.stopPropagation();
          void navigator.clipboard?.writeText(text).then(() => {
            setDone(true);
            window.setTimeout(() => setDone(false), 1400);
          });
        }}
      >
        {done ? <Check className="size-3.5 text-ok" /> : <Copy className="size-3.5" />}
      </button>
    </span>
  );
}

export function NetBanner({ net, platform, s, lang, onHide }: { net: NetView; platform: string; s: NetStrings; lang: "fa" | "en"; onHide?: () => void }) {
  const win = platform.startsWith("windows");
  const linux = platform.startsWith("linux");
  const sep = lang === "fa" ? "، " : ", ";
  const why = (r: string | null) => s.why[r ?? "unknown"] ?? r ?? "";
  const wired = net.ifaces.filter((i) => i.wired || i.why_not === "down");
  const ports = wired.length ? wired.map((i) => `${i.name} ${i.addrs.length ? i.addrs.join(" ") : s.noAddr}${i.wired ? "" : ` (${why(i.why_not)})`}`).join(sep) : s.none;
  const notUsed = net.ifaces.filter((i) => !i.wired && i.why_not !== "down");
  return (
    <div className="mb-4 rounded-lg border border-warn/35 bg-warn-soft px-3 py-2.5 text-[13px]" role="status" data-section="net-banner">
      <div className="flex items-start gap-2">
        <Network className="mt-0.5 size-4 shrink-0 text-warn" />
        <div className="min-w-0 flex-1 space-y-1">
          <div className="font-semibold text-warn">
            <BidiText text={s.title} />
          </div>
          <div className="text-muted">
            <BidiText text={s.body} />
          </div>
          <div>
            <BidiText text={s.fix} />
          </div>
          {(linux || !win) && (
            <div className="text-[12.5px] text-muted">
              {s.linux} <Command text={s.linuxCmd} s={s} />
            </div>
          )}
          {(win || !linux) && (
            <div className="text-[12.5px] text-muted">
              {s.windows} <Command text={s.windowsCmd} s={s} />
            </div>
          )}
          <div className="text-[12px] text-dim">
            <BidiText text={fillList(s.now, ports)} />
          </div>
          {notUsed.length > 0 && (
            <div className="text-[12px] text-dim">
              <BidiText text={fillList(s.notUsed, notUsed.map((i) => `${i.name} (${why(i.why_not)})`).join(sep))} />
            </div>
          )}
        </div>
        {onHide && (
          <IconButton label={s.hide} onClick={onHide}>
            <X className="size-4" />
          </IconButton>
        )}
      </div>
    </div>
  );
}
