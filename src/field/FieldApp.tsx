import clsx from "clsx";
import { CheckCircle2, CircleAlert, Database, HardDrive, Languages, Loader2, Lock, Moon, RefreshCw, RotateCw, Search, Sun, Unplug, XCircle } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";

import { NetBanner, onBoardNet } from "../components/NetBanner";
import { Badge, BidiText, Button, Card, Dot } from "../components/primitives";
import { netEn, netFa } from "../i18n/net";
import { fill, makeFmt, type Fmt } from "../lib/format";
import { asError, field, isTauri } from "./api";
import { PooriSerial } from "./PooriSerial";
import { en, fa, type FieldStrings } from "./strings";
import type { BoardNet, Dataset, FieldBoard, FieldInfo, FieldView, SwitchOutcome } from "./types";

// BASIR Station HIL: one page, one function. It finds the board by itself (10.0.0.2–4, a wired port on 10.0.0.x),
// shows what the board's serial-HIL config replays, lists the datasets on the board and switches to one of them.

/** How often the board is looked for while none is connected, and its state read once connected. */
export const SEARCH_MS = 4000;
export const POLL_MS = 2500;
/** A link down for this long: let the board go and look for it again (it may have been swapped). */
export const LOST_MS = 25000;

type Phase = { kind: "searching" } | { kind: "pick"; boards: FieldBoard[] } | { kind: "connecting"; ip: string } | { kind: "connected" };
type Op = { kind: "idle" } | { kind: "confirm"; d: Dataset } | { kind: "switching"; d: Dataset } | { kind: "done"; out: SwitchOutcome } | { kind: "error"; message: string };

function stored<T extends string>(key: string, allowed: readonly T[], fallback: T): T {
  try {
    const v = localStorage.getItem(key) as T | null;
    return v && allowed.includes(v) ? v : fallback;
  } catch {
    return fallback;
  }
}

function keep(key: string, v: string) {
  try {
    localStorage.setItem(key, v);
  } catch {
    // a private window: the choice lasts this session only
  }
}

function Logo() {
  return (
    <svg viewBox="0 0 32 32" className="size-9 shrink-0" aria-hidden>
      <rect x="1" y="1" width="30" height="30" rx="8" fill="var(--c-accent-soft)" stroke="var(--c-accent)" strokeOpacity="0.5" />
      <circle cx="16" cy="16" r="5.2" fill="none" stroke="var(--c-accent)" strokeWidth="2" />
      <circle cx="16" cy="16" r="1.8" fill="var(--c-accent)" />
      <path d="M16 4.5v4M16 23.5v4M4.5 16h4M23.5 16h4" stroke="var(--c-accent)" strokeWidth="2" strokeLinecap="round" />
    </svg>
  );
}

function Mono({ text, title }: { text: string | null | undefined; title?: string }) {
  if (!text) return <span className="text-dim">—</span>;
  return (
    <bdi className="mono min-w-0 break-all" dir="ltr" title={title ?? text}>
      {text}
    </bdi>
  );
}

const leaf = (p: string | null | undefined) => (p ? p.replace(/\/+$/, "").split("/").pop() ?? p : null);

function areaName(a: Dataset["area"], s: FieldStrings, lang: "fa" | "en", kind?: string): string {
  if (!a) return (kind && s.kind[kind]) || s.noArea;
  return lang === "fa" ? a.fa ?? a.en : a.en;
}

function errorText(e: { code: string; message: string }, s: FieldStrings): string {
  return s.errors[e.code] ?? e.message;
}

function Row({ k, children }: { k: ReactNode; children: ReactNode }) {
  return (
    <div className="flex min-w-0 items-baseline justify-between gap-3 py-1">
      <dt className="shrink-0 text-[12.5px] text-muted">{k}</dt>
      <dd className="min-w-0 text-end text-[13.5px]">{children}</dd>
    </div>
  );
}

function BoardCard({ v, s, onRefresh, onLeave, busy }: { v: FieldView; s: FieldStrings; onRefresh: () => void; onLeave: () => void; busy: boolean }) {
  const b = v.board;
  const tone = v.link === "connected" ? "ok" : "warn";
  return (
    <Card
      title={s.board}
      icon={<HardDrive className="size-4" />}
      actions={
        <>
          <Button size="sm" variant="ghost" icon={<RefreshCw className="size-3.5" />} onClick={onRefresh} disabled={busy}>
            {s.refresh}
          </Button>
          <Button size="sm" variant="ghost" icon={<Unplug className="size-3.5" />} onClick={onLeave} disabled={busy}>
            {s.disconnect}
          </Button>
        </>
      }
    >
      <div className="flex items-center gap-3" data-section="board">
        <Dot tone={tone} pulse={v.link !== "connected"} />
        <div className="min-w-0 flex-1">
          <div className="text-[16px] font-semibold">
            <Mono text={b.hostname ?? b.ip} />
          </div>
          <div className="mt-0.5 flex flex-wrap gap-x-4 gap-y-1 text-[12.5px] text-muted">
            <span>
              {s.serial}: <Mono text={b.serial} />
            </span>
            <span>
              {s.ip}: <Mono text={b.ip} />
            </span>
            <span>
              {s.login}: {b.auth ? s.auth[b.auth] ?? b.auth : "—"}
            </span>
          </div>
        </div>
      </div>
      {v.link !== "connected" && (
        <p className="mt-3 flex items-center gap-2 text-[13px] text-warn" role="status">
          <Loader2 className="size-4 animate-spin" />
          {v.link === "lost" ? s.lost : s.reconnecting}
        </p>
      )}
    </Card>
  );
}

function CurrentCard({ v, s, f, lang }: { v: FieldView; s: FieldStrings; f: Fmt; lang: "fa" | "en" }) {
  const c = v.current;
  const ro = v.read_only;
  let basir: ReactNode;
  if (v.basir_runs_it) {
    basir = (
      <span className="flex items-center gap-1.5 text-ok">
        <CheckCircle2 className="size-4" />
        {v.frames_loaded != null ? fill(s.runsItFrames, { frames: f.int(v.frames_loaded) }) : s.runsIt}
      </span>
    );
  } else {
    basir = (
      <span className="flex items-center gap-1.5 text-muted">
        <CircleAlert className="size-4" />
        {v.service_active ? s.notOnIt : s.serviceStopped}
      </span>
    );
  }
  return (
    <Card title={s.current} icon={<Database className="size-4" />}>
      <div data-section="current">
        {ro && (
          <div className="mb-3 flex items-start gap-2 rounded-lg border border-info/30 bg-info-soft px-3 py-2 text-[13px]" role="note" data-section="read-only">
            <Lock className="mt-0.5 size-4 shrink-0 text-info" />
            <div>
              <div className="font-semibold text-info">{s.readOnlyTitle}</div>
              <BidiText text={fill(s.readOnly[ro] ?? ro, { config: v.running_config ?? "—" })} />
            </div>
          </div>
        )}
        {c?.data_file ? (
          <>
            <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1">
              <span className={clsx("text-[22px] font-bold leading-tight", !c.area && "text-muted")}>{areaName(c.area, s, lang, v.datasets.find((d) => d.id === c.dataset)?.kind)}</span>
              <Mono text={c.name} title={c.data_file} />
            </div>
            <dl className="mt-2 grid grid-cols-1 gap-x-8 sm:grid-cols-2">
              <Row k={s.folder}>
                <Mono text={c.images_dir} />
              </Row>
              <Row k={s.framesTitle}>{c.frames != null ? f.int(c.frames) : "—"}</Row>
              <Row k={s.duration}>{c.duration_s != null ? f.minutes(c.duration_s) : "—"}</Row>
              <Row k={`${s.map} · ${s.dem}`}>
                <span className="inline-flex flex-wrap justify-end gap-x-2">
                  <Mono text={leaf(c.tiles_root)} title={c.tiles_root ?? undefined} />
                  <Mono text={leaf(c.dem_path)} title={c.dem_path ?? undefined} />
                </span>
              </Row>
            </dl>
            {!c.dataset && !v.datasets_loading && v.datasets.length > 0 && <p className="mt-1 text-[12.5px] text-warn">{s.notListed}</p>}
          </>
        ) : (
          <p className="text-[13px] text-muted">{s.noCurrent}</p>
        )}
        <div className="mt-3 border-t border-line pt-3 text-[13.5px]" data-section="basir">
          {basir}
          {v.restart_pending && <p className="mt-1 text-[12.5px] text-warn">{s.restartPending}</p>}
        </div>
      </div>
    </Card>
  );
}

function DatasetRow({ d, s, f, lang, chosen, selectable, locked, onPick }: { d: Dataset; s: FieldStrings; f: Fmt; lang: "fa" | "en"; chosen: boolean; selectable: boolean; locked: boolean; onPick: () => void }) {
  const can = selectable && !locked && d.usable && !d.current;
  return (
    <li>
      <label
        className={clsx(
          "flex items-start gap-3 rounded-lg border px-3 py-2.5 transition-colors",
          chosen ? "border-accent bg-accent-soft" : "border-line",
          can ? "cursor-pointer hover:border-line-strong" : "cursor-default",
          !d.usable && "opacity-70",
        )}
        data-dataset={d.name}
      >
        {selectable && <input type="radio" name="dataset" className="mt-1 accent-[var(--c-accent)]" checked={chosen} disabled={!can} onChange={onPick} aria-label={d.name} />}
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-baseline gap-x-2 gap-y-1">
            <span className={clsx("text-[14.5px] font-semibold", !d.area && "text-muted")}>{areaName(d.area, s, lang, d.kind)}</span>
            <Mono text={d.name} title={d.data_file} />
            {d.current && <Badge tone="accent">{s.isCurrent}</Badge>}
          </div>
          <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1 text-[12.5px] text-muted">
            <span>
              {f.int(d.frames)} {s.frames}
            </span>
            {d.duration_s != null && <span>{f.minutes(d.duration_s)}</span>}
            <span title={d.tiles_root ?? undefined}>
              {s.map}: {d.map_pct != null ? f.pct(d.map_pct) : "—"}
            </span>
            <span title={d.dem_path ?? undefined}>
              {s.dem}: {d.dem_pct != null ? f.pct(d.dem_pct) : "—"}
            </span>
          </div>
          {d.usable && d.warnings.length > 0 && (
            <ul className="mt-1 space-y-0.5 text-[12.5px] text-warn">
              {d.warnings.map((p) => (
                <li key={p} className="flex items-center gap-1.5">
                  <CircleAlert className="size-3.5 shrink-0" />
                  <BidiText text={s.warning[p] ?? p} />
                </li>
              ))}
            </ul>
          )}
          {!d.usable && (
            <ul className="mt-1 space-y-0.5 text-[12.5px] text-crit">
              {d.problems.map((p) => (
                <li key={p} className="flex items-center gap-1.5">
                  <XCircle className="size-3.5 shrink-0" />
                  <BidiText text={s.problem[p] ?? p} />
                </li>
              ))}
            </ul>
          )}
        </div>
      </label>
    </li>
  );
}

function DatasetsCard({ v, s, f, lang, chosen, busy, onPick }: { v: FieldView; s: FieldStrings; f: Fmt; lang: "fa" | "en"; chosen: string | null; busy: boolean; onPick: (id: string) => void }) {
  const selectable = !v.read_only;
  const locked = v.switching || busy;
  return (
    <Card title={s.datasets} icon={<Database className="size-4" />} actions={v.datasets_loading ? <Loader2 className="size-4 animate-spin text-dim" /> : undefined}>
      <div data-section="datasets">
        {selectable && <p className="mb-3 text-[12.5px] text-muted">{s.datasetsHint}</p>}
        {v.datasets_error && <p className="mb-2 text-[13px] text-crit">{fill(s.datasetsError, { message: errorText(v.datasets_error, s) })}</p>}
        {v.datasets.length === 0 ? (
          <p className="flex items-center gap-2 text-[13px] text-muted">
            {v.datasets_loading ? (
              <>
                <Loader2 className="size-4 animate-spin" />
                {s.datasetsLoading}
              </>
            ) : (
              s.datasetsNone
            )}
          </p>
        ) : (
          <ul className="space-y-2" role={selectable ? "radiogroup" : undefined} aria-label={s.datasets}>
            {v.datasets.map((d) => (
              <DatasetRow key={d.id} d={d} s={s} f={f} lang={lang} chosen={chosen === d.id} selectable={selectable} locked={locked} onPick={() => onPick(d.id)} />
            ))}
          </ul>
        )}
      </div>
    </Card>
  );
}

function SwitchBar({ v, s, f, lang, chosen, op, setOp, onSwitch }: { v: FieldView; s: FieldStrings; f: Fmt; lang: "fa" | "en"; chosen: Dataset | null; op: Op; setOp: (o: Op) => void; onSwitch: (d: Dataset) => void }) {
  if (v.read_only) return null;
  const busy = op.kind === "switching" || v.switching;
  return (
    <div className="rounded-xl border border-line bg-card p-4" data-section="switch">
      {op.kind === "confirm" ? (
        <div className="space-y-3" role="alertdialog" aria-label={s.switch}>
          <p className="text-[14px]">
            <BidiText text={fill(s.confirm, { name: `${areaName(op.d.area, s, lang, op.d.kind)} · ${op.d.name}` })} />
          </p>
          {v.mohajer_live && <p className="text-[12.5px] text-warn">{s.confirmLive}</p>}
          <div className="flex flex-wrap gap-2">
            <Button variant="primary" icon={<RotateCw className="size-4" />} onClick={() => onSwitch(op.d)}>
              {s.confirmYes}
            </Button>
            <Button variant="ghost" onClick={() => setOp({ kind: "idle" })}>
              {s.cancel}
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 text-[13.5px]">
            {chosen ? (
              <span>
                <span className="font-semibold">{areaName(chosen.area, s, lang, chosen.kind)}</span> <Mono text={chosen.name} />
                <span className="text-muted">
                  {" · "}
                  {f.int(chosen.frames)} {s.frames}
                </span>
              </span>
            ) : (
              <span className="text-muted">{s.pickOne}</span>
            )}
          </div>
          <Button variant="primary" icon={<RotateCw className="size-4" />} busy={busy} disabled={!chosen || busy} onClick={() => chosen && setOp({ kind: "confirm", d: chosen })}>
            {s.switch}
          </Button>
        </div>
      )}
      {busy && (
        <div className="mt-3 flex items-start gap-2 text-[13px]" role="status" data-state="switching">
          <Loader2 className="mt-0.5 size-4 shrink-0 animate-spin text-accent" />
          <div>
            <div>{s.switching}</div>
            <div className="text-[12px] text-dim">{s.switchingHint}</div>
          </div>
        </div>
      )}
      {op.kind === "done" && <Result out={op.out} s={s} f={f} onClose={() => setOp({ kind: "idle" })} />}
      {op.kind === "error" && (
        <div className="mt-3 flex items-start gap-2 rounded-lg border border-crit/30 bg-crit-soft px-3 py-2 text-[13px] text-crit" role="alert" data-state="error">
          <XCircle className="mt-0.5 size-4 shrink-0" />
          <BidiText text={fill(s.failed, { message: op.message })} className="min-w-0 flex-1" />
          <button className="text-[12px] underline" onClick={() => setOp({ kind: "idle" })}>
            {s.close}
          </button>
        </div>
      )}
    </div>
  );
}

function Result({ out, s, f, onClose }: { out: SwitchOutcome; s: FieldStrings; f: Fmt; onClose: () => void }) {
  const ok = out.ok && out.verified !== false && !out.basir_error;
  let text: string;
  if (!out.ok) text = fill(s.failed, { message: out.error ? errorText(out.error, s) : "—" });
  else if (out.basir_error) text = fill(s.doneBasirError, { error: out.basir_error });
  else if (out.verified === false) text = s.doneUnverified;
  else if (out.frames_loaded != null) text = fill(s.doneFrames, { name: out.name, frames: f.int(out.frames_loaded) });
  else text = fill(s.done, { name: out.name });
  return (
    <div className={clsx("mt-3 flex items-start gap-2 rounded-lg border px-3 py-2 text-[13px]", ok ? "border-ok/30 bg-ok-soft text-ok" : "border-warn/35 bg-warn-soft text-warn")} role="status" data-state={ok ? "done" : "warn"}>
      {ok ? <CheckCircle2 className="mt-0.5 size-4 shrink-0" /> : <CircleAlert className="mt-0.5 size-4 shrink-0" />}
      <div className="min-w-0 flex-1">
        <BidiText text={text} />
        {!out.ok && out.error && out.error.message !== text && (
          <div className="mt-0.5 text-[12px] text-muted">
            <Mono text={out.error.message} />
          </div>
        )}
        {out.backup && (
          <div className="mt-0.5 text-[12px] text-muted">
            <BidiText text={fill(s.backup, { path: out.backup })} />
          </div>
        )}
      </div>
      <button className="text-[12px] underline" onClick={onClose}>
        {s.close}
      </button>
    </div>
  );
}

function FlightCamera({ online, s }: { online: boolean; s: FieldStrings }) {
  const [image, setImage] = useState<string | null>(null);
  useEffect(() => {
    setImage(null);
    if (!online || !field.frame) return;
    let gone = false;
    let cursor = "";
    let timer: number;
    let expiry: number;
    const poll = async () => {
      try {
        const frame = await field.frame!(cursor);
        if (gone) return;
        if (!frame || (cursor && !cursor.startsWith(frame.source + ":"))) setImage(null);
        cursor = frame?.cursor ?? "";
        if (frame?.jpeg) {
          setImage("data:image/jpeg;base64," + frame.jpeg);
          window.clearTimeout(expiry);
          expiry = window.setTimeout(() => setImage(null), 6500);
        }
      } catch {
        if (gone) return;
        cursor = "";
        setImage(null);
      }
      if (!gone) timer = window.setTimeout(() => void poll(), 1200);
    };
    void poll();
    return () => {
      gone = true;
      window.clearTimeout(timer);
      window.clearTimeout(expiry);
    };
  }, [online]);
  return <Card title={s.camera}>
    <div data-section="flight-camera">
      <p className="mb-3 text-sm">{s.ins}</p>
      {online && image ? <img src={image} alt={s.camera} className="mx-auto max-h-[65vh] max-w-full object-contain" />
        : <p role="status" className="text-muted">{s.noFrame}</p>}
    </div>
  </Card>;
}

function LoginHelp({ b, s }: { b: FieldBoard; s: FieldStrings }) {
  const auth = b.error?.code === "field.login_refused" || b.error?.code === "field.no_credentials";
  return <div data-state="refused" className="text-start text-sm text-warn">
    <BidiText text={auth ? fill(s.refused, { ip: b.ip }) : b.ip + " · " + (b.error ? errorText(b.error, s) : s.noFrame)} />
    {auth && <details><summary>{s.sshHelp}</summary>
      <p>{s.testLogin}</p><code dir="ltr">ssh vns@{b.ip}</code>
      <p>{s.keyHelp}</p>
      <code dir="ltr">ssh-keygen -t ed25519</code>
      <p>{s.publicKey}</p>
      <code dir="ltr">{'Get-Content "$env:USERPROFILE\\.ssh\\id_ed25519.pub"'}</code>
    </details>}
  </div>;
}

function Searching({ s, hosts, refused, onNow, sep, noLink }: { s: FieldStrings; hosts: string[]; refused: FieldBoard[]; onNow: () => void; sep: string; noLink: boolean }) {
  return (
    <Card>
      <div className="flex flex-col items-center gap-3 py-8 text-center" data-state="searching" role="status">
        <Loader2 className={clsx("size-8 animate-spin", noLink ? "text-warn" : "text-accent")} />
        <div className="text-[16px] font-semibold">
          <BidiText text={noLink ? s.waitingNet : fill(s.searching, { hosts: hosts.join(sep) })} />
        </div>
        <p className="max-w-md text-[13px] text-muted">{s.searchingHint}</p>
        {refused.map((b) => (
          <LoginHelp key={b.ip} b={b} s={s} />
        ))}
        <Button size="sm" icon={<Search className="size-3.5" />} onClick={onNow}>
          {s.searchNow}
        </Button>
      </div>
    </Card>
  );
}

function Pick({ s, boards, onPick, onAgain }: { s: FieldStrings; boards: FieldBoard[]; onPick: (ip: string) => void; onAgain: () => void }) {
  return (
    <Card title={s.pickTitle} icon={<HardDrive className="size-4" />} actions={<Button size="sm" variant="ghost" icon={<Search className="size-3.5" />} onClick={onAgain}>{s.searchNow}</Button>}>
      <ul className="space-y-2" data-state="pick">
        {boards.map((b) => (
          <li key={b.ip} className="flex items-center justify-between gap-3 rounded-lg border border-line px-3 py-2.5">
            <div className="min-w-0">
              <div className="font-semibold">
                <Mono text={b.hostname ?? b.ip} />
              </div>
              <div className="text-[12.5px] text-muted">
                {s.serial}: <Mono text={b.serial} /> · {s.ip}: <Mono text={b.ip} />
              </div>
              {b.error && <div className="text-[12.5px] text-warn"><LoginHelp b={b} s={s} /></div>}
            </div>
            <Button size="sm" variant="primary" disabled={!b.auth} onClick={() => onPick(b.ip)}>
              {s.pick}
            </Button>
          </li>
        ))}
      </ul>
    </Card>
  );
}

export default function FieldApp() {
  const [lang, setLang] = useState<"fa" | "en">(() => stored("basir-hil-lang", ["fa", "en"] as const, "fa"));
  const [theme, setTheme] = useState<"dark" | "light">(() => stored("basir-hil-theme", ["dark", "light"] as const, "dark"));
  const s = lang === "fa" ? fa : en;
  const f = useMemo(() => makeFmt(lang, true), [lang]);
  const sep = lang === "fa" ? "، " : ", ";
  const [info, setInfo] = useState<FieldInfo | null>(null);
  const [net, setNet] = useState<BoardNet | null>(null);
  const [tab, setTab] = useState<"board" | "serial">("board");
  const [phase, setPhase] = useState<Phase>({ kind: "searching" });
  const [refused, setRefused] = useState<FieldBoard[]>([]);
  const [view, setView] = useState<FieldView | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [op, setOp] = useState<Op>({ kind: "idle" });
  const [manualIp, setManualIp] = useState("");
  const [manualError, setManualError] = useState<ReturnType<typeof asError> | null>(null);
  const [kick, setKick] = useState(0);
  const lostSince = useRef<number | null>(null);

  useEffect(() => {
    document.documentElement.lang = lang;
    document.documentElement.dir = lang === "fa" ? "rtl" : "ltr";
    document.title = s.product;
    keep("basir-hil-lang", lang);
  }, [lang, s.product]);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    keep("basir-hil-theme", theme);
  }, [theme]);
  useEffect(() => {
    void field
      .info()
      .then(setInfo)
      .catch(() => undefined);
  }, []);

  // not connected: look for the board every few seconds (the wired 10.0.0.x port first)
  useEffect(() => {
    if (phase.kind !== "searching") return;
    let gone = false;
    let timer: number | undefined;
    const tick = async () => {
      try {
        const n = await field.net();
        if (gone) return;
        setNet(n);
        if (onBoardNet(n)) {
          const r = await field.search(true);
          if (gone) return;
          setRefused(r.boards.filter((b) => !b.auth));
          if (r.connected) {
            setView(r.connected);
            setPhase({ kind: "connected" });
            return;
          }
          const open = r.boards.filter((b) => b.auth);
          if (open.length > 1) {
            setPhase({ kind: "pick", boards: r.boards });
            return;
          }
        }
      } catch {
        // the next round tries again
      }
      if (!gone) timer = window.setTimeout(() => void tick(), SEARCH_MS);
    };
    void tick();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [phase.kind, kick]);

  // connected: the board's state every few seconds; a link down for long goes back to searching
  const readState = useCallback(async () => {
    const v = await field.state();
    if (!v) {
      setView(null);
      setPhase({ kind: "searching" });
      return;
    }
    setView(v);
    if (v.link === "connected") lostSince.current = null;
    else if (lostSince.current == null) lostSince.current = Date.now();
    else if (Date.now() - lostSince.current > LOST_MS) {
      lostSince.current = null;
      await field.disconnect();
      setView(null);
      setPhase({ kind: "searching" });
    }
  }, []);
  useEffect(() => {
    if (phase.kind !== "connected") return;
    let gone = false;
    let timer: number | undefined;
    const tick = async () => {
      try {
        await readState();
      } catch {
        // shown on the next round
      }
      if (!gone) timer = window.setTimeout(() => void tick(), POLL_MS);
    };
    timer = window.setTimeout(() => void tick(), POLL_MS);
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [phase.kind, readState]);

  // a choice that is no longer on the list (or became the current one) is dropped
  useEffect(() => {
    if (!view || !chosen) return;
    const d = view.datasets.find((x) => x.id === chosen);
    if (view.datasets.length && (!d || !d.usable || d.current)) setChosen(null);
  }, [view, chosen]);

  const connectTo = async (ip: string, password?: string) => {
    setManualError(null);
    setPhase({ kind: "connecting", ip });
    try {
      setView(await field.connect(ip, password));
      setPhase({ kind: "connected" });
    } catch (e) {
      if (password !== undefined) setManualError(asError(e));
      setRefused([{ ip, port: 22, hostname: null, serial: null, model: null, auth: null, error: asError(e) }]);
      setPhase({ kind: "searching" });
    }
  };
  const leave = async () => {
    await field.disconnect();
    setView(null);
    setRefused([]);
    setChosen(null);
    setOp({ kind: "idle" });
    setPhase({ kind: "searching" });
  };
  const refresh = async () => {
    try {
      setView(await field.refresh());
    } catch {
      // the state poll shows the link
    }
  };
  const doSwitch = async (d: Dataset) => {
    setOp({ kind: "switching", d });
    try {
      const out = await field.switchTo({ data_file: d.id, tiles_root: d.tiles_root, dem_path: d.dem_path });
      setOp({ kind: "done", out });
      if (out.view) setView(out.view);
      setChosen(null);
    } catch (e) {
      const err = asError(e);
      setOp({ kind: "error", message: errorText(err, s) });
      if (err.code === "field.board_changed" || err.code === "field.dataset_unknown") void refresh();
    }
    void readState().catch(() => undefined);
  };

  const chosenDs = view?.datasets.find((d) => d.id === chosen) ?? null;
  const hosts = info?.hosts ?? ["10.0.0.2", "10.0.0.3", "10.0.0.4"];
  const selectedIp = manualIp || refused[0]?.ip || hosts[0];
  const showNet = net && !onBoardNet(net) && phase.kind !== "connected";
  return (
    <div className="min-h-full">
      <header className="sticky top-0 z-10 border-b border-line bg-panel/95 backdrop-blur">
        <div className="mx-auto flex max-w-[960px] items-center gap-3 px-5 py-3">
          <Logo />
          <div className="min-w-0 flex-1">
            <div className="text-[17px] font-bold leading-tight">{s.product}</div>
            <div className="text-[12px] text-muted">{s.tagline}</div>
          </div>
          <Button size="sm" variant="ghost" icon={<Languages className="size-3.5" />} onClick={() => setLang(lang === "fa" ? "en" : "fa")}>
            {s.lang}
          </Button>
          <Button size="sm" variant="ghost" icon={theme === "dark" ? <Sun className="size-3.5" /> : <Moon className="size-3.5" />} onClick={() => setTheme(theme === "dark" ? "light" : "dark")}>
            {theme === "dark" ? s.light : s.dark}
          </Button>
        </div>
      </header>
      <main className="mx-auto max-w-[960px] space-y-4 px-5 py-5">
        {isTauri && (
          <nav className="flex flex-wrap gap-2" aria-label={s.product}>
            <Button size="sm" variant={tab === "board" ? "primary" : "ghost"} aria-pressed={tab === "board"} onClick={() => setTab("board")}>{s.pooriSerial.board}</Button>
            <Button size="sm" variant={tab === "serial" ? "primary" : "ghost"} aria-pressed={tab === "serial"} onClick={() => setTab("serial")}>{s.pooriSerial.title}</Button>
          </nav>
        )}
        {isTauri && <section hidden={tab !== "serial"}><PooriSerial s={s.pooriSerial} active={tab === "serial"} /></section>}
        <section hidden={tab !== "board"} className="space-y-4">
        {(phase.kind === "searching" || phase.kind === "pick") && (
          <Card title={s.manualConnect} icon={<Lock className="size-4" />}>
            <form className="flex flex-wrap items-end gap-3" onSubmit={(event) => {
              event.preventDefault();
              const data = new FormData(event.currentTarget);
              const password = String(data.get("password") ?? "");
              if (password) void connectTo(selectedIp, password);
            }}>
              <label className="flex flex-col gap-1 text-[13px] text-muted">
                {s.boardAddress}
                <select dir="ltr" className="rounded-lg border border-line bg-panel px-2 py-1.5 text-main" value={selectedIp} onChange={(event) => {
                  setManualIp(event.target.value);
                  setManualError(null);
                }}>
                  {hosts.map((ip) => <option key={ip}>{ip}</option>)}
                </select>
              </label>
              <label className="flex flex-col gap-1 text-[13px] text-muted">
                {s.sshPassword}
                <input type="password" dir="ltr" autoComplete="off" name="password" required className="rounded-lg border border-line bg-panel px-2 py-1.5 text-main" />
              </label>
              <Button type="submit" size="sm">{s.manualConnect}</Button>
            </form>
            {manualError && <p role="alert" className="mt-2 text-[13px] text-crit">{errorText(manualError, s)}</p>}
          </Card>
        )}
        {showNet && <NetBanner net={net} platform={info?.platform ?? ""} s={lang === "fa" ? netFa : netEn} lang={lang} />}
        {phase.kind === "searching" && <Searching s={s} hosts={hosts} refused={refused} sep={sep} noLink={!!showNet} onNow={() => setKick((k) => k + 1)} />}
        {phase.kind === "pick" && <Pick s={s} boards={phase.boards} onPick={(ip) => void connectTo(ip)} onAgain={() => setPhase({ kind: "searching" })} />}
        {phase.kind === "connecting" && (
          <Card>
            <div className="flex items-center justify-center gap-2 py-8 text-[15px]" role="status" data-state="connecting">
              <Loader2 className="size-5 animate-spin text-accent" />
              <BidiText text={fill(s.connecting, { ip: phase.ip })} />
            </div>
          </Card>
        )}
        {phase.kind === "connected" && view && (
          <div className="space-y-4" data-state="connected">
            <BoardCard v={view} s={s} onRefresh={() => void refresh()} onLeave={() => void leave()} busy={op.kind === "switching"} />
            {view.mode === "flight" ? <FlightCamera key={view.board.ip} online={view.link === "connected" && view.service_active} s={s} /> : <>
            <CurrentCard v={view} s={s} f={f} lang={lang} />
            <DatasetsCard v={view} s={s} f={f} lang={lang} chosen={chosen} busy={op.kind === "switching"} onPick={(id) => {
              setChosen(id);
              if (op.kind !== "switching") setOp({ kind: "idle" });
            }} />
            <SwitchBar v={view} s={s} f={f} lang={lang} chosen={chosenDs} op={op} setOp={setOp} onSwitch={(d) => void doSwitch(d)} />
            </>}
          </div>
        )}
        </section>
        <footer className="pt-2 text-center text-[11.5px] text-dim">
          {s.product} · {info ? fill(s.version, { v: info.version }) : ""}
        </footer>
      </main>
    </div>
  );
}
