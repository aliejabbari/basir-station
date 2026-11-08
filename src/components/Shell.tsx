import clsx from "clsx";
import { Camera, CheckCircle2, FileCog, FolderClock, Info, Languages, Loader2, Map as MapIcon, Moon, Network, Power, Radar, RefreshCw, RotateCw, ShieldAlert, Sun, TriangleAlert, X, XCircle } from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { useI18n } from "../i18n";
import { api } from "../lib/api";
import { useBoard, useStore, type Page } from "../lib/store";
import type { BoardNet } from "../lib/types";
import { BoardPicker } from "./Boards";
import { Badge, BidiText, IconButton, Mono } from "./ui";

const NAV: { page: Page; icon: ReactNode }[] = [
  { page: "status", icon: <ShieldAlert className="size-[18px]" /> },
  { page: "recordings", icon: <FolderClock className="size-[18px]" /> },
  { page: "map", icon: <MapIcon className="size-[18px]" /> },
  { page: "camera", icon: <Camera className="size-[18px]" /> },
  { page: "live", icon: <Radar className="size-[18px]" /> },
  { page: "software", icon: <FileCog className="size-[18px]" /> },
];

function Logo() {
  return (
    <svg viewBox="0 0 32 32" className="size-8" aria-hidden>
      <rect x="1" y="1" width="30" height="30" rx="8" fill="var(--c-accent-soft)" stroke="var(--c-accent)" strokeOpacity="0.5" />
      <circle cx="16" cy="16" r="5.2" fill="none" stroke="var(--c-accent)" strokeWidth="2" />
      <circle cx="16" cy="16" r="1.8" fill="var(--c-accent)" />
      <path d="M16 4.5v4M16 23.5v4M4.5 16h4M23.5 16h4" stroke="var(--c-accent)" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

export function Sidebar() {
  const { t } = useI18n();
  const page = useStore((s) => s.page);
  const go = useStore((s) => s.go);
  const board = useBoard();
  const setBoardUi = useStore((s) => s.setBoardUi);
  const version = useStore((s) => s.appInfo?.version);
  const connected = !!board?.snapshot;
  return (
    <aside className="flex w-[200px] shrink-0 flex-col border-e border-line bg-panel">
      <div className="flex items-center gap-2.5 px-4 pb-4 pt-4">
        <Logo />
        <div className="min-w-0">
          <div className="text-[15px] font-bold leading-5">{t.app.name}</div>
          <div className="text-[11.5px] text-dim">{t.app.tagline}</div>
        </div>
      </div>
      <nav className="flex flex-1 flex-col gap-0.5 px-2.5">
        {NAV.map((n) => {
          const active = page === n.page;
          // ground control also replays a run folder of this computer: open without a board
          const disabled = !connected && n.page !== "live";
          return (
            <button
              key={n.page}
              disabled={disabled}
              title={disabled ? t.nav.needBoard : undefined}
              aria-current={active ? "page" : undefined}
              onClick={() => go(n.page)}
              className={clsx(
                "relative flex h-10 items-center gap-2.5 rounded-lg px-3 text-[14px] transition-colors",
                active ? "bg-accent-soft font-semibold text-accent" : "text-muted hover:bg-raised hover:text-fg",
                disabled && "cursor-not-allowed opacity-40 hover:bg-transparent hover:text-muted",
              )}
            >
              {active && <span className="absolute inset-y-1.5 start-0 w-[3px] rounded-full bg-accent" />}
              {n.icon}
              <span className="flex-1 text-start">{t.nav[n.page]}</span>
            </button>
          );
        })}
      </nav>
      <div className="px-2.5 pb-3">
        <button onClick={() => setBoardUi({ kind: "about" })} className="flex h-9 w-full items-center gap-2.5 rounded-lg px-3 text-[13px] text-muted transition-colors hover:bg-raised hover:text-fg">
          <Info className="size-[17px]" />
          {t.nav.about}
        </button>
        <div className="mt-1 px-3 text-[11px] text-dim">
          <bdi className="mono">v{version ?? "…"}</bdi>
        </div>
      </div>
    </aside>
  );
}

function useNow(ms = 1000) {
  const [now, setNow] = useState(Date.now() / 1000);
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now() / 1000), ms);
    return () => window.clearInterval(id);
  }, [ms]);
  return now;
}

/** The answer in one chip: ready, look at these, or not ready. */
export function ReadinessChip({ compact }: { compact?: boolean }) {
  const { t } = useI18n();
  const board = useBoard();
  const go = useStore((s) => s.go);
  const r = board?.snapshot?.readiness;
  if (!r || r.state === "unknown") return null;
  const tone = r.state === "ready" ? "ok" : r.state === "attention" ? "warn" : "crit";
  const icon = r.state === "ready" ? <CheckCircle2 className="size-3.5" /> : r.state === "attention" ? <TriangleAlert className="size-3.5" /> : <XCircle className="size-3.5" />;
  const text = t.status.chip[r.state];
  return (
    <button onClick={() => go("status")} title={t.status.verdict[r.state]}>
      <Badge tone={tone} className={compact ? "" : "px-2 py-1 text-[12.5px]"}>
        {icon}
        {text}
      </Badge>
    </button>
  );
}

/** Shut the Jetson down or restart it, from the top bar: a plan (BASIR stops first) the operator confirms. */
function PowerMenu() {
  const { t } = useI18n();
  const board = useBoard();
  const requestAction = useStore((s) => s.requestAction);
  const markPower = useStore((s) => s.markPower);
  const disconnect = useStore((s) => s.disconnect);
  const toast = useStore((s) => s.toast);
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("mousedown", away);
    window.addEventListener("keydown", esc);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("keydown", esc);
    };
  }, [open]);
  if (!board?.snapshot) return null;
  const key = board.key;
  const run = (op: "poweroff" | "reboot") => {
    setOpen(false);
    requestAction(key, { kind: "power", op }, (out) => {
      if (!out.ok) return;
      markPower(key, op);
      if (op === "poweroff") {
        // the board leaves on purpose: show it as shut down, not as a lost link
        toast({ kind: "info", title: t.ux.power.offTitle, body: t.ux.power.offBody, ttl: 12000 });
        void disconnect(key);
      } else {
        toast({ kind: "info", title: t.ux.power.rebootTitle, body: t.ux.power.rebooting, ttl: 12000 });
      }
    });
  };
  return (
    <div className="relative" ref={ref}>
      <IconButton label={t.ux.power.menu} onClick={() => setOpen(!open)} aria-expanded={open}>
        <Power className="size-4" />
      </IconButton>
      {open && (
        <div className="enter absolute end-0 top-10 z-40 w-[290px] overflow-hidden rounded-xl border border-line bg-card p-1.5 shadow-2xl">
          <button className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-[13px] hover:bg-raised" onClick={() => run("reboot")}>
            <RotateCw className="size-4 text-muted" />
            {t.ux.power.reboot}
          </button>
          <button className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-[13px] text-crit hover:bg-crit-soft" onClick={() => run("poweroff")}>
            <Power className="size-4" />
            {t.ux.power.poweroff}
          </button>
          <p className="px-3 pb-1 pt-1.5 text-[11.5px] leading-5 text-dim">{t.ux.power.menuNote}</p>
        </div>
      )}
    </div>
  );
}

/** A board restarted from here: a note while it is away, instead of a connection error. */
export function PowerBanner() {
  const { t, fill } = useI18n();
  const board = useBoard();
  const pw = useStore((s) => (board ? s.power[board.key] : undefined));
  const now = useNow();
  if (!board || pw?.op !== "reboot") return null;
  return (
    <div className="mb-4 flex items-center gap-2 rounded-lg border border-accent/35 bg-accent-soft px-3 py-2 text-[13px]">
      <Loader2 className="size-4 shrink-0 animate-spin text-accent" />
      <span className="flex-1">{t.ux.power.rebooting}</span>
      <span className="text-[12px] text-dim">{fill(t.ux.power.waited, { s: String(Math.max(0, Math.round(now - pw.at))) })}</span>
    </div>
  );
}

/** Boards live on 10.0.0.x behind a wired Ethernet port: a warning (that does not block anything) when no wired
 * Ethernet port of this computer has an address there. Wi-Fi, bridges and VPNs never count. */
export function onBoardNet(net: BoardNet): boolean {
  return net.links.some((n) => /^10\.0\.0\.\d+$/.test(n.addr));
}

export function NetworkBanner() {
  const { t, fill, lang } = useI18n();
  const platform = useStore((s) => s.appInfo?.platform ?? "");
  const [net, setNet] = useState<BoardNet | null>(null);
  const [hidden, setHidden] = useState(false);
  useEffect(() => {
    let gone = false;
    const load = () =>
      void api
        .boardNet()
        .then((n) => !gone && setNet(n))
        .catch(() => undefined);
    load();
    const id = window.setInterval(load, 15000);
    window.addEventListener("focus", load);
    return () => {
      gone = true;
      window.clearInterval(id);
      window.removeEventListener("focus", load);
    };
  }, []);
  if (!net || hidden || onBoardNet(net)) return null;
  const win = platform.startsWith("windows");
  const linux = platform.startsWith("linux");
  const sep = lang === "fa" ? "، " : ", ";
  const why = (r: string | null) => t.ux.net.why[r ?? "unknown"] ?? r ?? "";
  const wired = net.ifaces.filter((i) => i.wired || i.why_not === "down");
  const ports = wired.length ? wired.map((i) => `${i.name} ${i.addrs.length ? i.addrs.join(" ") : t.ux.net.noAddr}${i.wired ? "" : ` (${why(i.why_not)})`}`).join(sep) : t.ux.net.none;
  const notUsed = net.ifaces.filter((i) => !i.wired && i.why_not !== "down");
  return (
    <div className="mb-4 rounded-lg border border-warn/35 bg-warn-soft px-3 py-2.5 text-[13px]" role="status">
      <div className="flex items-start gap-2">
        <Network className="mt-0.5 size-4 shrink-0 text-warn" />
        <div className="min-w-0 flex-1 space-y-1">
          <div className="font-semibold text-warn">
            <BidiText text={t.ux.net.title} />
          </div>
          <div className="text-muted">
            <BidiText text={t.ux.net.body} />
          </div>
          <div>
            <BidiText text={t.ux.net.fix} />
          </div>
          {(linux || !win) && (
            <div className="text-[12.5px] text-muted">
              {t.ux.net.linux} <Mono copy>{t.ux.net.linuxCmd}</Mono>
            </div>
          )}
          {(win || !linux) && (
            <div className="text-[12.5px] text-muted">
              {t.ux.net.windows} <Mono copy>{t.ux.net.windowsCmd}</Mono>
            </div>
          )}
          <div className="text-[12px] text-dim">
            <BidiText text={fill(t.ux.net.now, { list: ports })} />
          </div>
          {notUsed.length > 0 && (
            <div className="text-[12px] text-dim">
              <BidiText text={fill(t.ux.net.notUsed, { list: notUsed.map((i) => `${i.name} (${why(i.why_not)})`).join(sep) })} />
            </div>
          )}
        </div>
        <IconButton label={t.ux.net.hide} onClick={() => setHidden(true)}>
          <X className="size-4" />
        </IconButton>
      </div>
    </div>
  );
}

export function TopBar() {
  const { t, f } = useI18n();
  const board = useBoard();
  const refresh = useStore((s) => s.refresh);
  const lang = useStore((s) => s.lang);
  const setLang = useStore((s) => s.setLang);
  const theme = useStore((s) => s.theme);
  const setTheme = useStore((s) => s.setTheme);
  const now = useNow();
  const stale = board?.lastUpdate ? now - board.lastUpdate > 15 : false;
  return (
    <header className="flex h-14 shrink-0 items-center gap-3 border-b border-line bg-panel/70 px-4 backdrop-blur">
      <BoardPicker />
      {board?.snapshot && <ReadinessChip />}
      <div className="flex-1" />
      {board?.snapshot && (
        <div className="hidden items-center gap-1.5 md:flex">
          <span className={clsx("text-[12px]", stale ? "text-warn" : "text-dim")} title={t.status.updated}>
            {board.state === "refreshing" ? t.conn.refreshing : f.ago(board.lastUpdate, now)}
          </span>
          <IconButton label={t.common.refresh} onClick={() => void refresh(board.key, false)} disabled={board.state === "refreshing"}>
            <RefreshCw className={clsx("size-4", board.state === "refreshing" && "animate-spin")} />
          </IconButton>
        </div>
      )}
      <PowerMenu />
      <div className="flex items-center gap-1 border-s border-line ps-3">
        <IconButton label="فارسی / English" onClick={() => setLang(lang === "fa" ? "en" : "fa")}>
          <span className="flex items-center gap-0.5 text-[11.5px] font-semibold">
            <Languages className="size-4" />
            {lang === "fa" ? "EN" : "فا"}
          </span>
        </IconButton>
        <IconButton label="theme" onClick={() => setTheme(theme === "light" ? "dark" : "light")}>
          {theme === "light" ? <Moon className="size-4" /> : <Sun className="size-4" />}
        </IconButton>
      </div>
    </header>
  );
}

export function Toasts() {
  const toasts = useStore((s) => s.toasts);
  const dismiss = useStore((s) => s.dismiss);
  return (
    <div className="pointer-events-none fixed bottom-4 end-4 z-[70] flex w-[min(380px,calc(100vw-2rem))] flex-col gap-2">
      {toasts.map((t) => (
        <div
          key={t.id}
          role="status"
          className={clsx(
            "enter pointer-events-auto flex items-start gap-2.5 rounded-xl border bg-card px-3.5 py-3 shadow-xl",
            t.kind === "error" ? "border-crit/40" : t.kind === "warn" ? "border-warn/40" : t.kind === "success" ? "border-ok/40" : "border-line",
          )}
        >
          <div className="mt-0.5">
            {t.kind === "error" ? <XCircle className="size-4 text-crit" /> : t.kind === "warn" ? <TriangleAlert className="size-4 text-warn" /> : t.kind === "success" ? <CheckCircle2 className="size-4 text-ok" /> : <Info className="size-4 text-info" />}
          </div>
          <div className="min-w-0 flex-1">
            <div className="text-[13.5px] font-semibold">{t.title}</div>
            {t.body && <div className="mt-0.5 text-[12.5px] text-muted">{t.body}</div>}
          </div>
          <button className="text-dim hover:text-fg" onClick={() => dismiss(t.id)} aria-label="dismiss">
            <X className="size-4" />
          </button>
        </div>
      ))}
    </div>
  );
}
