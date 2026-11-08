import clsx from "clsx";
import { ChevronDown, CircleAlert, Cpu, KeyRound, Loader2, Lock, Network, Pencil, Plug, PlugZap, Plus, Power, Rocket, ScanSearch, Server, Square, Unplug, Usb, Wifi } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { acceptNewKey, connectProfile } from "../lib/connect";
import { useBoard, useStore } from "../lib/store";
import type { AuthKind, BoardFound, BoardNet, BoardScan, Profile, ProfileView, SavedPresence } from "../lib/types";
import { AboutDialog } from "./About";
import { FlashDialog } from "./Setup";
import { WizardButton } from "./wizard/Wizard";
import { Badge, BidiText, Button, Dialog, Dot, EmptyState, Field, IconButton, inputCls, Mono, sevTone, Td, Th } from "./ui";

export function emptyProfile(host = ""): Profile {
  return {
    id: "",
    name: "",
    host,
    port: 22,
    user: "vns",
    auth: "password",
    key_path: null,
    expected_serial: null,
    notes: "",
    created_unix: 0,
    last_serial: null,
    last_hostname: null,
    last_seen_unix: null,
  };
}

// ─────────────────────────── add or edit a board ───────────────────────────

function ProfileDialog({ initial, onClose }: { initial: Profile; onClose: () => void }) {
  const { t, fill } = useI18n();
  const loadProfiles = useStore((s) => s.loadProfiles);
  const toast = useStore((s) => s.toast);
  const [p, setP] = useState<Profile>(initial);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [touched, setTouched] = useState(false);
  const [more, setMore] = useState(initial.auth !== "password" || initial.port !== 22 || (initial.name !== "" && initial.name !== initial.host));
  const isNew = !initial.id;
  const set = <K extends keyof Profile>(k: K, v: Profile[K]) => setP((x) => ({ ...x, [k]: v }));
  const errHost = !p.host.trim() ? t.board.required : null;
  const errUser = !p.user.trim() ? t.board.required : null;
  const errPort = p.port < 1 || p.port > 65535 ? t.board.badPort : null;
  const valid = !errHost && !errUser && !errPort;
  const save = async () => {
    setTouched(true);
    if (!valid) return;
    setBusy(true);
    try {
      await api.saveProfile({ ...p, name: p.name.trim(), host: p.host.trim(), user: p.user.trim() }, password || null);
      await loadProfiles();
      onClose();
    } catch (e) {
      toast({ kind: "error", title: asError(e).message });
    } finally {
      setBusy(false);
    }
  };
  const remove = async () => {
    if (!window.confirm(fill(t.board.confirmDelete, { name: p.name || p.host }))) return;
    try {
      await api.deleteProfile(p.id);
      await loadProfiles();
      onClose();
    } catch (e) {
      toast({ kind: "error", title: asError(e).message });
    }
  };
  const authOpts: { v: AuthKind; label: string; icon: React.ReactNode }[] = [
    { v: "password", label: t.board.password, icon: <Lock className="size-3.5" /> },
    { v: "key", label: t.board.key, icon: <KeyRound className="size-3.5" /> },
    { v: "agent", label: t.board.agent, icon: <PlugZap className="size-3.5" /> },
  ];
  return (
    <Dialog
      open
      onClose={onClose}
      title={isNew ? t.board.addTitle : t.board.editTitle}
      footer={
        <>
          {!isNew && (
            <Button variant="danger" className="me-auto" onClick={() => void remove()}>
              {t.board.delete}
            </Button>
          )}
          <Button variant="ghost" onClick={onClose}>
            {t.common.cancel}
          </Button>
          <Button variant="primary" onClick={() => void save()} busy={busy}>
            {t.common.save}
          </Button>
        </>
      }
    >
      <form
        className="grid grid-cols-6 gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div className="col-span-4">
          <Field label={t.board.host} error={touched ? errHost : null}>
            <input className={clsx(inputCls, "mono")} dir="ltr" value={p.host} placeholder="10.0.0.3" autoFocus={isNew} onChange={(e) => set("host", e.target.value)} />
          </Field>
        </div>
        <div className="col-span-2">
          <Field label={t.board.user} error={touched ? errUser : null}>
            <input className={clsx(inputCls, "mono")} dir="ltr" value={p.user} onChange={(e) => set("user", e.target.value)} />
          </Field>
        </div>
        {p.auth === "password" && (
          <div className="col-span-6">
            <Field label={t.board.password} hint={isNew ? t.board.passwordNote : t.board.passwordKeep}>
              <input className={clsx(inputCls, "mono")} dir="ltr" type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} />
            </Field>
          </div>
        )}
        <div className="col-span-6">
          <button type="button" className="flex items-center gap-1 text-[12.5px] text-muted hover:text-fg" onClick={() => setMore(!more)} aria-expanded={more}>
            <ChevronDown className={clsx("size-4 transition-transform", more && "rotate-180")} />
            {t.board.advanced}
          </button>
        </div>
        {more && (
          <>
            <div className="col-span-4">
              <Field label={t.board.name}>
                <input className={inputCls} value={p.name} placeholder={t.board.namePh} onChange={(e) => set("name", e.target.value)} />
              </Field>
            </div>
            <div className="col-span-2">
              <Field label={t.board.port} error={touched ? errPort : null}>
                <input className={clsx(inputCls, "mono")} dir="ltr" type="number" value={p.port} onChange={(e) => set("port", Number(e.target.value))} />
              </Field>
            </div>
            <div className="col-span-6">
              <span className="mb-1 block text-[12.5px] font-medium text-muted">{t.board.auth}</span>
              <div className="flex gap-2">
                {authOpts.map((o) => (
                  <button
                    type="button"
                    key={o.v}
                    onClick={() => set("auth", o.v)}
                    className={clsx(
                      "flex h-9 flex-1 items-center justify-center gap-1.5 rounded-lg border text-[13px] transition-colors",
                      p.auth === o.v ? "border-accent bg-accent-soft text-accent" : "border-line bg-raised text-muted hover:text-fg",
                    )}
                  >
                    {o.icon}
                    {o.label}
                  </button>
                ))}
              </div>
            </div>
            {p.auth === "key" && (
              <div className="col-span-6">
                <Field label={t.board.keyPath}>
                  <div className="flex gap-2">
                    <input className={clsx(inputCls, "mono")} dir="ltr" value={p.key_path ?? ""} placeholder="~/.ssh/id_ed25519" onChange={(e) => set("key_path", e.target.value || null)} />
                    {api.kind === "tauri" && (
                      <Button
                        type="button"
                        onClick={async () => {
                          const f = await api.pickKeyFile(t.board.keyPath);
                          if (f) set("key_path", f);
                        }}
                      >
                        {t.board.browse}
                      </Button>
                    )}
                  </div>
                </Field>
              </div>
            )}
          </>
        )}
        <button type="submit" className="hidden" />
      </form>
    </Dialog>
  );
}

// ─────────────────────────── password ───────────────────────────

function PasswordPrompt({ view, onClose }: { view: ProfileView; onClose: () => void }) {
  const { t, fill } = useI18n();
  const [pw, setPw] = useState("");
  const [remember, setRemember] = useState(true);
  const submit = () => {
    if (!pw) return;
    onClose();
    void connectProfile(view, pw, remember);
  };
  return (
    <Dialog
      open
      onClose={onClose}
      title={fill(t.board.askPassword, { user: view.profile.user, host: view.profile.host })}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t.common.cancel}
          </Button>
          <Button variant="primary" disabled={!pw} onClick={submit}>
            {t.common.connect}
          </Button>
        </>
      }
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
        className="space-y-3"
      >
        <input className={clsx(inputCls, "mono")} dir="ltr" type="password" autoFocus value={pw} onChange={(e) => setPw(e.target.value)} />
        <label className="flex items-center gap-2 text-[13px] text-muted">
          <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
          {t.board.passwordNote}
        </label>
      </form>
    </Dialog>
  );
}

// ─────────────────────────── find boards ───────────────────────────

/** A per-computer switch kept in this window's storage (absent storage: the default). */
export function useLocalFlag(key: string, initial: boolean): [boolean, (v: boolean) => void] {
  const [v, setV] = useState(() => {
    try {
      const s = window.localStorage.getItem(key);
      return s == null ? initial : s === "1";
    } catch {
      return initial;
    }
  });
  const set = (x: boolean) => {
    setV(x);
    try {
      window.localStorage.setItem(key, x ? "1" : "0");
    } catch {
      /* storage may be off; the switch still works for this window */
    }
  };
  return [v, set];
}

/** Save a found board (with the key that opened it, if one did) and connect: one click. */
async function addAndConnect(x: BoardFound) {
  const p = emptyProfile(x.ip);
  p.port = x.port;
  if (x.identity) {
    p.user = x.identity.user;
    p.auth = x.identity.auth === "agent" ? "agent" : "key";
    p.key_path = x.identity.key_path;
  }
  const st = useStore.getState();
  const saved = await api.saveProfile(p, null);
  await st.loadProfiles();
  const view = useStore.getState().profiles.find((v) => v.profile.id === saved.id) ?? { profile: saved, has_password: false, demo: false };
  await connectProfile(view);
}

/** The boards a search found, each with its one-click connect. */
function FoundTable({ found, onPick }: { found: BoardFound[]; onPick?: () => void }) {
  const { t, fill } = useI18n();
  const toast = useStore((s) => s.toast);
  const boards = useStore((s) => s.boards);
  const profiles = useStore((s) => s.profiles);
  const select = useStore((s) => s.select);
  const go = useStore((s) => s.go);
  const [busy, setBusy] = useState<string | null>(null);
  const how = (x: BoardFound) => (x.known_by === "host_key" ? t.ux.scan.byKey : x.known_by === "login" ? t.ux.scan.byLogin : x.shared_key ? t.ux.scan.sharedKey : null);
  return (
    <div className="overflow-x-auto">
      <table className="w-full">
        <thead className="border-b border-line">
          <tr>
            <Th>{t.board.address}</Th>
            <Th>{t.ux.scan.board}</Th>
            <Th>SSH</Th>
            <Th />
          </tr>
        </thead>
        <tbody>
          {found.map((x) => {
            const view = profiles.find((v) => v.profile.id === x.profile_id);
            const b = view ? boards[view.profile.id] : undefined;
            const connected = !!b?.snapshot && (b.state === "connected" || b.state === "refreshing");
            // named only when certain (its host key, or its serial read by a key login); a banner names nothing
            const name = view?.profile.name ?? x.known_hostname ?? (x.known_by ? null : x.identity?.hostname) ?? null;
            const serial = x.known_serial;
            return (
              <tr key={x.ip} className="border-b border-line/60 last:border-0">
                <Td>
                  <Mono>{x.ip}</Mono>
                </Td>
                <Td>
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-[13px] font-medium">{name ?? <span className="text-muted">{t.ux.scan.sshDevice}</span>}</span>
                    {serial && <bdi className="mono text-[11px] text-dim">…{serial.slice(-4)}</bdi>}
                    {view && <Badge tone="accent">{t.ux.scan.saved}</Badge>}
                    {x.jetson ? <Badge tone="ok">{t.ux.scan.jetson}</Badge> : name ? <Badge>{t.ux.scan.sshDevice}</Badge> : null}
                  </div>
                  {(how(x) || x.identity?.model) && (
                    <div className="mt-0.5 text-[11.5px] text-dim">
                      {how(x)}
                      {x.identity?.model && <> · <bdi>{x.identity.model}</bdi></>}
                    </div>
                  )}
                </Td>
                <Td className="text-[12px] text-muted">
                  <Mono>{x.banner?.replace(/^SSH-2\.0-/, "") ?? "—"}</Mono>
                </Td>
                <Td className="text-end">
                  <Button
                    size="sm"
                    variant={x.jetson ? "primary" : "secondary"}
                    busy={busy === x.ip || b?.state === "connecting"}
                    icon={view ? <Plug className="size-3.5" /> : <Plus className="size-3.5" />}
                    onClick={async () => {
                      if (connected && view) {
                        select(view.profile.id);
                        go("status");
                        onPick?.();
                        return;
                      }
                      setBusy(x.ip);
                      try {
                        onPick?.();
                        if (view && (view.profile.host !== x.ip || view.profile.port !== x.port)) {
                          // the board answered at another address than the one it was saved with: it moved
                          await api.saveProfile({ ...view.profile, host: x.ip, port: x.port }, null);
                          await useStore.getState().loadProfiles();
                          await connectProfile(useStore.getState().profiles.find((v) => v.profile.id === view.profile.id) ?? view);
                        } else if (view) await connectProfile(view);
                        else await addAndConnect(x);
                      } catch (e) {
                        toast({ kind: "error", title: asError(e).message });
                      } finally {
                        setBusy(null);
                      }
                    }}
                  >
                    {view ? (view.profile.host === x.ip ? t.ux.scan.connect : fill(t.ux.scan.connectAt, { ip: x.ip })) : t.ux.scan.addConnect}
                  </Button>
                </Td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

/** This computer's wired Ethernet links on 10.0.0.x, or why there is none (the interfaces, judged). */
export function LinkLine({ net }: { net: BoardNet | null }) {
  const { t, fill, lang } = useI18n();
  if (!net) return <Loader2 className="size-4 animate-spin text-dim" />;
  const why = (r: string | null) => t.ux.net.why[r ?? "unknown"] ?? r ?? "";
  const notUsed = net.ifaces.filter((i) => !i.wired);
  return (
    <div className="space-y-1 text-[12.5px]">
      {net.links.length > 0 ? (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-dim">{t.ux.scan.through}</span>
          {net.links.map((n) => (
            <Badge key={`${n.iface}${n.addr}`} tone="ok">
              <Mono>{`${n.iface} ${n.addr}/${n.prefix}`}</Mono>
            </Badge>
          ))}
        </div>
      ) : (
        <div className="rounded-lg border border-warn/35 bg-warn-soft px-3 py-2 text-warn">{t.ux.scan.noLink}</div>
      )}
      {notUsed.length > 0 && (
        <div className="text-[11.5px] text-dim">
          <BidiText text={fill(t.ux.net.notUsed, { list: notUsed.map((i) => `${i.name} (${why(i.why_not)})`).join(lang === "fa" ? "، " : ", ") })} />
        </div>
      )}
    </div>
  );
}

function ScanDialog({ onClose }: { onClose: () => void }) {
  const { t, f } = useI18n();
  const toast = useStore((s) => s.toast);
  const setLastScan = useStore((s) => s.setLastScan);
  const [net, setNet] = useState<BoardNet | null>(null);
  const [scan, setScan] = useState<BoardScan | null>(null);
  const [busy, setBusy] = useState(false);
  const [prog, setProg] = useState<[number, number]>([0, 0]);
  const [tryKeys, setTryKeys] = useLocalFlag("basir.scan.tryKeys", true);
  const run = async (keys = tryKeys) => {
    setBusy(true);
    setScan(null);
    setProg([0, 0]);
    try {
      const r = await api.scanBoards(22, keys);
      setScan(r);
      setNet({ links: r.links, ifaces: r.ifaces });
      setLastScan(r);
    } catch (e) {
      toast({ kind: "error", title: asError(e).message });
    } finally {
      setBusy(false);
    }
  };
  useEffect(() => {
    void api.boardNet().then(setNet).catch(() => setNet({ links: [], ifaces: [] }));
    let off: (() => void) | undefined;
    void api.onScanProgress((d, tot) => setProg([d, tot])).then((u) => (off = u));
    void run();
    return () => {
      off?.();
      void api.cancelScan();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const found = scan?.found ?? null;
  return (
    <Dialog
      open
      wide
      onClose={onClose}
      title={t.board.scanTitle}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t.common.close}
          </Button>
          {busy ? (
            <Button variant="secondary" icon={<Square className="size-3.5" />} onClick={() => void api.cancelScan()}>
              {t.ux.scan.stop}
            </Button>
          ) : (
            <Button variant="primary" onClick={() => void run()} icon={<Network className="size-4" />}>
              {t.board.find}
            </Button>
          )}
        </>
      }
    >
      <p className="mb-2 text-[12.5px] text-muted">{t.ux.scan.scope}</p>
      <div className="mb-3">
        <LinkLine net={net} />
      </div>
      <label className="mb-3 flex items-center gap-2 text-[12.5px] text-muted">
        <input type="checkbox" checked={tryKeys} disabled={busy} onChange={(e) => setTryKeys(e.target.checked)} />
        <KeyRound className="size-3.5" />
        {t.ux.scan.tryKeys}
      </label>
      {busy && (
        <div className="mb-3">
          <div className="h-1.5 overflow-hidden rounded-full bg-raised">
            <div className="h-full rounded-full bg-accent transition-all" style={{ width: `${prog[1] ? (100 * prog[0]) / prog[1] : 5}%` }} />
          </div>
          <div className="mt-1 text-[12px] text-dim">
            {t.board.scanning} {prog[1] ? `${f.int(prog[0])} / ${f.int(prog[1])}` : ""}
          </div>
        </div>
      )}
      {scan?.searched && found && found.length === 0 && <div className="text-[13px] text-muted">{t.board.scanNone}</div>}
      {found && found.length > 0 && <FoundTable found={found} onPick={onClose} />}
    </Dialog>
  );
}

/** While no board is connected: the network is searched every minute (port 22 and host keys only), and
 * the boards found are offered with one click. */
function AutoFind() {
  const { t } = useI18n();
  const setLastScan = useStore((s) => s.setLastScan);
  const [on, setOn] = useLocalFlag("basir.scan.auto", true);
  const anyConnected = useStore((s) => Object.values(s.boards).some((b) => !!b.snapshot));
  const dialogOpen = useStore((s) => s.boardUi?.kind === "scan");
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (!on || anyConnected || dialogOpen) return;
    let gone = false;
    let timer: number | undefined;
    const run = async () => {
      setBusy(true);
      try {
        const r = await api.scanBoards(22, false);
        if (!gone) setLastScan(r);
      } catch {
        /* a failed search is tried again in a minute */
      } finally {
        if (!gone) {
          setBusy(false);
          timer = window.setTimeout(() => void run(), 60000);
        }
      }
    };
    void run();
    return () => {
      gone = true;
      window.clearTimeout(timer);
    };
  }, [on, anyConnected, dialogOpen, setLastScan]);
  return (
    <label className="flex items-center gap-2 text-[12.5px] text-muted" title={t.ux.scan.autoHint}>
      <input type="checkbox" checked={on} onChange={(e) => setOn(e.target.checked)} />
      {busy ? <Loader2 className="size-3.5 animate-spin text-accent" /> : <ScanSearch className="size-3.5" />}
      {t.ux.scan.auto}
    </label>
  );
}

// ─────────────────────────── a host key that changed ───────────────────────────

function SecurityDialog({ result, previous, onClose }: { result: import("../lib/types").ConnectResult; previous: string; onClose: () => void }) {
  const { t, fill } = useI18n();
  return (
    <Dialog
      open
      tone="crit"
      onClose={onClose}
      title={t.security.changedTitle}
      footer={
        <>
          <Button
            variant="danger"
            onClick={async () => {
              onClose();
              await useStore.getState().disconnect(result.board_key);
            }}
          >
            {t.security.reject}
          </Button>
          <Button onClick={() => acceptNewKey(result)}>{t.security.accept}</Button>
        </>
      }
    >
      <div className="space-y-3 text-[13.5px]">
        <p>{fill(t.security.changed, { serial: result.snapshot.report.identity?.serial ?? "—" })}</p>
        <div className="rounded-lg border border-line bg-raised p-3 text-[12.5px]">
          <div className="text-dim">{t.security.previous}</div>
          <Mono>{previous}</Mono>
          <div className="mt-2 text-dim">{t.security.current}</div>
          <Mono>{result.host_key?.fingerprint}</Mono>
        </div>
      </div>
    </Dialog>
  );
}

/** The board dialog that is open (rendered once, in the app). */
export function BoardDialogs() {
  const ui = useStore((s) => s.boardUi);
  const setBoardUi = useStore((s) => s.setBoardUi);
  const loadProfiles = useStore((s) => s.loadProfiles);
  if (!ui) return null;
  const close = () => {
    setBoardUi(null);
    void loadProfiles();
  };
  if (ui.kind === "edit") return <ProfileDialog initial={ui.profile} onClose={close} />;
  if (ui.kind === "scan") return <ScanDialog onClose={close} />;
  if (ui.kind === "password") return <PasswordPrompt view={ui.view} onClose={close} />;
  if (ui.kind === "security") return <SecurityDialog result={ui.result} previous={ui.previous} onClose={close} />;
  if (ui.kind === "about") return <AboutDialog onClose={close} />;
  return null;
}

// ─────────────────────────── the board picker (top bar) ───────────────────────────

function useProfiles() {
  const profiles = useStore((s) => s.profiles);
  const demo = useStore((s) => s.appInfo?.demo ?? false);
  return profiles.filter((p) => demo || !p.demo);
}

export function BoardPicker() {
  const { t } = useI18n();
  const board = useBoard();
  const boards = useStore((s) => s.boards);
  const select = useStore((s) => s.select);
  const disconnect = useStore((s) => s.disconnect);
  const setBoardUi = useStore((s) => s.setBoardUi);
  const go = useStore((s) => s.go);
  const profiles = useProfiles();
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
  const id = board?.snapshot?.report.identity;
  const cur = profiles.find((p) => p.profile.id === board?.key);
  const label = cur?.profile.name || id?.hostname || t.board.pick;
  const restarting = useStore((s) => (board ? s.power[board.key]?.op === "reboot" : false));
  const tone = !board ? "neutral" : restarting && board.state !== "connected" && board.state !== "refreshing" ? "accent" : board.state === "error" || board.state === "lost" ? "crit" : board.state === "connecting" ? "accent" : board.snapshot?.readiness.state === "blocked" ? "crit" : board.snapshot?.readiness.state === "attention" ? "warn" : "ok";
  return (
    <div className="relative" ref={ref}>
      <button
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        className={clsx("flex h-9 max-w-[320px] items-center gap-2 rounded-lg border px-3 text-[13.5px] transition-colors", board ? "border-accent/40 bg-accent-soft" : "border-line bg-raised hover:border-line-strong")}
      >
        <Dot tone={tone} pulse={board?.state === "connecting" || board?.state === "refreshing"} />
        <span className="truncate font-semibold">{label}</span>
        {id?.serial && <bdi className="mono text-[11px] text-dim">…{id.serial.slice(-4)}</bdi>}
        <ChevronDown className={clsx("size-4 shrink-0 text-muted transition-transform", open && "rotate-180")} />
      </button>
      {open && (
        <div className="enter absolute start-0 top-11 z-40 w-[340px] overflow-hidden rounded-xl border border-line bg-card shadow-2xl">
          <div className="max-h-[320px] overflow-y-auto p-1.5">
            {profiles.length === 0 && <div className="px-3 py-4 text-center text-[12.5px] text-muted">{t.board.empty}</div>}
            {profiles.map((v) => {
              const b = boards[v.profile.id];
              const connected = b?.state === "connected" || b?.state === "refreshing";
              const bid = b?.snapshot?.report.identity;
              const dot = b?.state === "error" || b?.state === "lost" ? "crit" : b?.state === "connecting" ? "accent" : connected ? sevTone(b?.snapshot?.worst) : "neutral";
              return (
                <div key={v.profile.id} className={clsx("group flex items-center gap-1 rounded-lg px-1", board?.key === v.profile.id && "bg-accent-soft")}>
                  <button
                    className="flex min-w-0 flex-1 items-center gap-2.5 px-2 py-2 text-start"
                    onClick={() => {
                      setOpen(false);
                      if (connected) {
                        select(v.profile.id);
                        go("status");
                      } else void connectProfile(v);
                    }}
                  >
                    <Dot tone={dot} pulse={b?.state === "connecting"} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-[13.5px] font-medium">{v.profile.name || v.profile.host}</span>
                      <span className="block truncate text-[11.5px] text-dim">
                        <bdi className="mono">{`${v.profile.user}@${v.profile.host}`}</bdi>
                        {(bid?.serial ?? v.profile.last_serial) && <bdi className="mono"> · …{(bid?.serial ?? v.profile.last_serial)!.slice(-4)}</bdi>}
                      </span>
                    </span>
                    {!connected && b?.state !== "connecting" && <Plug className="size-4 text-dim group-hover:text-accent" />}
                  </button>
                  {!v.demo && (
                    <IconButton label={t.common.edit} className="opacity-0 group-hover:opacity-100 focus:opacity-100" onClick={() => { setOpen(false); setBoardUi({ kind: "edit", profile: v.profile }); }}>
                      <Pencil className="size-3.5" />
                    </IconButton>
                  )}
                </div>
              );
            })}
          </div>
          <div className="border-t border-line p-1.5">
            <button className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-[13px] hover:bg-raised" onClick={() => { setOpen(false); setBoardUi({ kind: "edit", profile: emptyProfile() }); }}>
              <Plus className="size-4 text-muted" />
              {t.board.add}
            </button>
            <button className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-[13px] hover:bg-raised" onClick={() => { setOpen(false); setBoardUi({ kind: "scan" }); }}>
              <ScanSearch className="size-4 text-muted" />
              {t.board.find}
            </button>
            <button className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-[13px] text-accent hover:bg-accent-soft" onClick={() => { setOpen(false); useStore.getState().openWizard(null); }}>
              <Rocket className="size-4" />
              {t.wizard.entry}
            </button>
            {board && (
              <button className="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-[13px] text-crit hover:bg-crit-soft" onClick={() => { setOpen(false); void disconnect(board.key); }}>
                <Unplug className="size-4" />
                {t.common.disconnect}
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

// ─────────────────────────── shown in place of a page when no board is connected ───────────────────────────

export function BoardsHome() {
  const { t, f, fill } = useI18n();
  const [flash, setFlash] = useState(false);
  const scan = useStore((s) => s.lastScan);
  const boards = useStore((s) => s.boards);
  const power = useStore((s) => s.power);
  const setBoardUi = useStore((s) => s.setBoardUi);
  const profiles = useProfiles();
  // what answers on 10.0.0.x that no saved board is
  const fresh = (scan?.found ?? []).filter((x) => !x.profile_id);
  return (
    <div className="mx-auto max-w-[920px] pt-6">
      <FlashDialog open={flash} onClose={() => setFlash(false)} />
      <div className="mb-6 flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="flex items-center gap-2 text-[22px] font-bold">
            <Server className="size-5 text-accent" />
            {t.board.landingTitle}
          </h1>
          <p className="mt-1 max-w-xl text-[13px] text-muted">{t.board.landingHint}</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <WizardButton variant="primary" />
          <Button icon={<Usb className="size-4" />} onClick={() => setFlash(true)}>
            {t.setup.flash}
          </Button>
          <Button icon={<ScanSearch className="size-4" />} onClick={() => setBoardUi({ kind: "scan" })}>
            {t.board.find}
          </Button>
          <Button icon={<Plus className="size-4" />} onClick={() => setBoardUi({ kind: "edit", profile: emptyProfile() })}>
            {t.board.add}
          </Button>
        </div>
      </div>
      <div className="mb-4 flex flex-wrap items-center justify-between gap-2">
        <AutoFind />
      </div>
      {fresh.length > 0 && (
        <div className="mb-5 rounded-xl border border-accent/40 bg-accent-soft/40 p-3">
          <div className="mb-2 flex items-center gap-2 text-[13px] font-semibold">
            <Wifi className="size-4 text-accent" />
            {t.ux.scan.found}
          </div>
          <FoundTable found={fresh} />
        </div>
      )}
      {profiles.length === 0 ? (
        <EmptyState icon={<Cpu className="size-9" />} title={t.board.empty} />
      ) : (
        <div className="grid grid-cols-1 gap-3 md:grid-cols-2">
          {profiles.map((v) => {
            const b = boards[v.profile.id];
            const connecting = b?.state === "connecting";
            const off = power[v.profile.id]?.op === "poweroff" ? power[v.profile.id] : null;
            const err = b?.state === "error" && !off ? b.error : null;
            return (
              <div key={v.profile.id} className="flex flex-col rounded-xl border border-line bg-card p-4">
                <div className="flex items-start gap-3">
                  <div className="flex size-10 shrink-0 items-center justify-center rounded-lg bg-raised text-muted">
                    <Cpu className="size-5" />
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="flex items-center gap-2">
                      <span className="truncate text-[15px] font-semibold">{v.profile.name || v.profile.host}</span>
                      {v.demo && <Badge tone="info">demo</Badge>}
                      {off && (
                        <Badge>
                          <Power className="size-3" />
                          {fill(t.ux.power.offAt, { time: f.ago(off.at) })}
                        </Badge>
                      )}
                    </div>
                    <div className="mt-0.5 text-[12.5px] text-muted">
                      <Mono>{`${v.profile.user}@${v.profile.host}${v.profile.port !== 22 ? `:${v.profile.port}` : ""}`}</Mono>
                    </div>
                    <div className="mt-1 text-[12px] text-dim">
                      {v.profile.last_serial && (
                        <>
                          {t.board.serial} <bdi className="mono">…{v.profile.last_serial.slice(-4)}</bdi> ·{" "}
                        </>
                      )}
                      {t.board.lastSeen}: {v.profile.last_seen_unix ? f.ago(v.profile.last_seen_unix) : t.board.never}
                    </div>
                  </div>
                  {!v.demo && (
                    <IconButton label={t.common.edit} onClick={() => setBoardUi({ kind: "edit", profile: v.profile })}>
                      <Pencil className="size-4" />
                    </IconButton>
                  )}
                </div>
                <Presence p={scan?.saved.find((x) => x.profile_id === v.profile.id)} />
                {err && <ConnectError err={err} />}
                <Button className="mt-4" variant="primary" busy={connecting} icon={<Plug className="size-4" />} onClick={() => void connectProfile(v)}>
                  {connecting ? t.board.connecting : err ? t.common.reconnect : t.common.connect}
                </Button>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}

/** Where a saved board is after the last search: at its address only when the board answering there is this
 * board (its host key, or its serial); a board swapped into its slot is named. */
function Presence({ p }: { p: SavedPresence | undefined }) {
  const { t, fill } = useI18n();
  if (!p || p.state === "not_searched") return null;
  const name = p.other_hostname ?? (p.other_serial ? `…${p.other_serial.slice(-4)}` : "—");
  const text = fill(t.ux.presence[p.state] ?? p.state, { name }) + (p.seen_at ? ` ${fill(t.ux.presence.seenAt, { ip: p.seen_at })}` : "");
  const tone = p.state === "here" ? "text-ok" : p.state === "other_board" || p.state === "unknown_device" ? "text-warn" : "text-dim";
  return (
    <div className={clsx("mt-2 flex items-start gap-1.5 text-[12.5px]", tone)} data-presence={p.state}>
      {p.state === "here" ? <Wifi className="mt-0.5 size-3.5 shrink-0" /> : p.state === "absent" ? <Unplug className="mt-0.5 size-3.5 shrink-0" /> : <CircleAlert className="mt-0.5 size-3.5 shrink-0" />}
      <BidiText text={text} />
    </div>
  );
}

function ConnectError({ err }: { err: { code: string; message: string } }) {
  const i18n = useI18n();
  const e = i18n.error(err.code);
  return (
    <div className="mt-3 rounded-lg border border-crit/30 bg-crit-soft px-3 py-2 text-[12.5px]">
      <div className="flex items-center gap-1.5 font-semibold text-crit">
        <CircleAlert className="size-4" />
        {e.title}
      </div>
      {e.hint && <div className="mt-0.5 text-muted">{e.hint}</div>}
      <details className="mt-1 text-dim">
        <summary className="cursor-pointer select-none">{i18n.t.common.details}</summary>
        <Mono>{err.message}</Mono>
      </details>
    </div>
  );
}
