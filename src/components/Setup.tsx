import clsx from "clsx";
import { CheckCircle2, CircleAlert, CircleHelp, Copy, HardDriveDownload, Loader2, RefreshCw, Rocket, TriangleAlert, Usb, XCircle } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { FlashInfo, FlashPlan, FlashRequest, FlashStorage, MapCopyProgress, Setup, SetupItem, SoftwarePlan } from "../lib/types";
import { Badge, Button, Card, Dialog, Field, inputCls, Mono, Segmented } from "./ui";
import { WizardButton } from "./wizard/Wizard";

function StateIcon({ s }: { s: SetupItem["state"] }) {
  if (s === "ok") return <CheckCircle2 className="size-4 text-ok" />;
  if (s === "fail") return <XCircle className="size-4 text-crit" />;
  if (s === "warn") return <TriangleAlert className="size-4 text-warn" />;
  return <CircleHelp className="size-4 text-dim" />;
}

/** The one-time list a new board walks through, each item with what fixes it. */
export function SetupCard({ boardKey }: { boardKey: string }) {
  const { t, f, fill } = useI18n();
  const go = useStore((s) => s.go);
  const show = (k: string, v: unknown): string =>
    Array.isArray(v) ? v.join("، ") : v == null ? "—" : typeof v === "boolean" ? (v ? "✓" : "✗") : typeof v === "number" ? (k.endsWith("_s") ? f.duration(Math.abs(v)) : f.int(v)) : String(v);
  const requestAction = useStore((s) => s.requestAction);
  // asked again only when something the checklist reads has changed, not on every snapshot (every few
  // seconds); a failed ask keeps what is shown, and an equal answer changes nothing
  const sig = useStore((s) => {
    const snap = s.boards[boardKey]?.snapshot;
    if (!snap) return "";
    const units = (snap.report.services?.units ?? []).map((u) => `${u.name}:${u.active}:${u.enabled}`).join(",");
    const builds = (snap.report.builds?.builds ?? []).map((b) => `${b.name}:${b.binaries[0]?.mtime ?? ""}:${b.configs.length}`).join(",");
    const checks = snap.readiness.checks.map((c) => `${c.id}:${c.state}`).join(",");
    return [units, builds, checks, snap.warnings.map((w) => w.code).join(","), snap.report.identity?.boot_id ?? ""].join("|");
  });
  const [setup, setSetup] = useState<Setup | null>(null);
  const [copy, setCopy] = useState(false);
  const [flash, setFlash] = useState(false);
  const load = useCallback(
    () =>
      void api
        .setupChecklist(boardKey)
        .then((next) => setSetup((cur) => (cur && JSON.stringify(cur) === JSON.stringify(next) ? cur : next)))
        .catch(() => undefined),
    [boardKey],
  );
  useEffect(load, [load, sig]);
  if (!setup) return null;
  const all = setup.done === setup.items.length;
  return (
    <Card
      title={t.setup.title}
      icon={<Rocket className="size-4" />}
      actions={<Badge tone={all ? "ok" : "warn"}>{fill(t.setup.progress, { done: setup.done, total: setup.items.length })}</Badge>}
    >
      <ul className="divide-y divide-line">
        {setup.items.map((it) => {
          const p = it.params as Record<string, unknown>;
          // the 40-pin UART is a hardware fact: when it cannot be told, say so rather than name a guess
          const id = it.id === "uart_setup" && p.known === false ? "uart_setup_unknown" : it.id;
          const text = t.setup.items[id] ?? { t: it.id, ok: "", bad: "" };
          const params = id === "uart_setup_unknown" ? { ...p, reason: fill(t.ux.port.reasons[String(p.reason)] ?? String(p.reason), { controller: String(p.controller ?? "—") }) } : p;
          return (
            <li key={it.id} className="flex flex-wrap items-center gap-3 py-2">
              <StateIcon s={it.state} />
              <div className="min-w-0 flex-1">
                <div className="text-[13px] font-medium">{text.t}</div>
                <div className="text-[12px] text-muted">{fill(it.state === "ok" ? text.ok : text.bad, Object.fromEntries(Object.entries(params).map(([k, v]) => [k, show(k, v)])))}</div>
              </div>
              {it.fix?.kind === "action" && (
                <Button size="sm" onClick={() => it.fix?.kind === "action" && requestAction(boardKey, it.fix.action, load)}>
                  {t.setup.fix}
                </Button>
              )}
              {it.fix?.kind === "page" && (
                <Button size="sm" onClick={() => it.fix?.kind === "page" && go(it.fix.page)}>
                  {t.setup.open}
                </Button>
              )}
              {it.fix?.kind === "software" && (
                <Button size="sm" icon={<Copy className="size-3.5" />} onClick={() => setCopy(true)}>
                  {t.setup.copySoftware}
                </Button>
              )}
              {it.fix?.kind === "wizard" && <WizardButton size="sm" />}
              {it.fix?.kind === "flash" && (
                <Button size="sm" icon={<Usb className="size-3.5" />} onClick={() => setFlash(true)}>
                  {t.setup.flash}
                </Button>
              )}
            </li>
          );
        })}
      </ul>
      <div className="mt-2 flex flex-wrap gap-2">
        <WizardButton size="sm" variant="primary" />
        <Button size="sm" variant="ghost" icon={<Copy className="size-3.5" />} onClick={() => setCopy(true)}>
          {t.setup.copySoftware}
        </Button>
      </div>
      <SoftwareCopyDialog open={copy} to={boardKey} onClose={() => (setCopy(false), load())} />
      <FlashDialog open={flash} onClose={() => setFlash(false)} />
    </Card>
  );
}

/** BASIR from a board that runs it onto this one. */
export function SoftwareCopyDialog({ open, to, onClose }: { open: boolean; to: string; onClose: () => void }) {
  const { t, f, fill } = useI18n();
  const boards = useStore((s) => s.boards);
  const profiles = useStore((s) => s.profiles);
  const [from, setFrom] = useState("");
  const [plan, setPlan] = useState<SoftwarePlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [pw, setPw] = useState("");
  const [prog, setProg] = useState<MapCopyProgress | null>(null);
  const [id, setId] = useState<string | null>(null);
  const others = Object.values(boards).filter((b) => b.key !== to && b.state === "connected");
  const name = (k: string) => profiles.find((p) => p.profile.id === boards[k]?.profileId)?.profile.name ?? k;
  useEffect(() => (open ? void 0 : (setPlan(null), setErr(null), setProg(null), setId(null))), [open]);
  useEffect(() => void api.onMapCopy((p) => p.id === id && setProg(p)), [id]);
  const pick = async (k: string) => {
    setFrom(k);
    setPlan(null);
    setErr(null);
    if (!k) return;
    setBusy(true);
    try {
      setPlan(await api.softwarePlan(k, to));
    } catch (e) {
      setErr(asError(e).message);
    } finally {
      setBusy(false);
    }
  };
  const start = async () => {
    if (!plan) return;
    setBusy(true);
    setErr(null);
    try {
      setId(await api.startSoftwareCopy(plan, pw || null, !pw));
    } catch (e) {
      const x = asError(e);
      setErr(x.code === "sudo.needed" || x.code === "sudo.rejected" ? t.setup.sudoNeeded : x.message);
    } finally {
      setBusy(false);
    }
  };
  const noSpace = plan && plan.free != null && plan.bytes + 2 ** 30 > plan.free;
  return (
    <Dialog
      open={open}
      onClose={onClose}
      wide
      title={t.setup.copyTitle}
      footer={
        <>
          <Button onClick={onClose}>{t.common.close}</Button>
          {!id && (
            <Button variant="primary" icon={<Copy className="size-4" />} busy={busy} disabled={!plan || !!noSpace} onClick={() => void start()}>
              {t.setup.copyStart}
            </Button>
          )}
        </>
      }
    >
      <div className="space-y-3 text-[13px]">
        <p className="text-muted">{t.setup.copyIntro}</p>
        {others.length === 0 ? (
          <div className="rounded-lg border border-warn/40 bg-warn-soft px-3 py-2 text-warn">{t.setup.noOtherBoard}</div>
        ) : (
          <Field label={t.setup.from}>
            <select className={inputCls} value={from} onChange={(e) => void pick(e.target.value)}>
              <option value="">—</option>
              {others.map((b) => (
                <option key={b.key} value={b.key}>
                  {name(b.key)}
                </option>
              ))}
            </select>
          </Field>
        )}
        {busy && !plan && (
          <div className="flex items-center gap-2 text-muted">
            <Loader2 className="size-4 animate-spin" />
            {t.setup.measuring}
          </div>
        )}
        {plan && (
          <div className="space-y-1.5 rounded-lg border border-line p-3">
            <div>
              {t.setup.build}: <Mono>{plan.build}</Mono> {plan.label && <Badge tone="accent">{plan.label}</Badge>}
            </div>
            <div className="text-muted">
              {fill(t.setup.what, { items: plan.entries.join("، "), size: f.bytes(plan.bytes) })}
              {plan.free != null && ` · ${fill(t.setup.free, { size: f.bytes(plan.free) })}`}
            </div>
            {!plan.same_l4t && <div className="text-warn">{fill(t.setup.l4tDiffers, { a: plan.from_l4t ?? "?", b: plan.to_l4t ?? "?" })}</div>}
            {plan.replaces && <div className="text-muted">{fill(t.setup.replaces, { build: plan.build })}</div>}
            <div className="text-muted">{t.setup.copyConfigs}</div>
            {noSpace && <div className="text-crit">{t.setup.noSpace}</div>}
            <div className="text-warn">{t.setup.calibNote}</div>
          </div>
        )}
        {plan && !id && (
          <Field label={t.actions.sudo} hint={t.setup.sudoHint}>
            <input type="password" className={inputCls} value={pw} onChange={(e) => setPw(e.target.value)} />
          </Field>
        )}
        {prog && (
          <div className="rounded-lg border border-line p-3">
            <div className={clsx("font-medium", prog.state === "failed" ? "text-crit" : prog.state === "done" ? "text-ok" : "")}>{t.maps.copyStates[prog.state]}</div>
            <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-raised">
              <div className="h-full rounded-full bg-accent" style={{ width: `${prog.state === "done" ? 100 : Math.min(100, (100 * prog.bytes) / Math.max(1, prog.bytes_total))}%` }} />
            </div>
            <div className="mt-1 text-[12px] text-muted">
              {f.bytes(prog.bytes)} / {f.bytes(prog.bytes_total)}
              {prog.rate_bps > 0 && ` · ${f.bytes(prog.rate_bps)}/s`}
              {prog.eta_s != null && ` · ${f.duration(prog.eta_s)}`}
            </div>
            {prog.meta && <Mono className="mt-1 block text-[12px]">{prog.meta}</Mono>}
            {prog.error && <Mono className="mt-1 block text-[12px] text-crit">{prog.error}</Mono>}
          </div>
        )}
        {err && <div className="text-crit">{err}</div>}
      </div>
    </Dialog>
  );
}

/** A new board from zero: bake the user, hostname and IP into the kit's rootfs, flash, done. */
export function FlashDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t, fill } = useI18n();
  const toast = useStore((s) => s.toast);
  const [info, setInfo] = useState<FlashInfo | null>(null);
  const [req, setReq] = useState<FlashRequest>({ l4t_dir: "", board_conf: "jetson-orin-nano-devkit-super", storage: "nvme", user: "vns", password: "", hostname: "vns-05", ip_cidr: "10.0.0.5/24", gateway: null, iface: "enP8p1s0" });
  const [plan, setPlan] = useState<FlashPlan | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [script, setScript] = useState<string | null>(null);
  const refresh = useCallback(async (extra: string[] = []) => {
    const i = await api.flashInfo(extra);
    setInfo(i);
    setReq((r) => (r.l4t_dir || !i.kits.length ? r : { ...r, l4t_dir: i.kits[0].path }));
  }, []);
  useEffect(() => {
    if (open) void refresh();
  }, [open, refresh]);
  useEffect(() => setPlan(null), [req]);
  const kit = info?.kits.find((k) => k.path === req.l4t_dir) ?? null;
  const set = <K extends keyof FlashRequest>(k: K, v: FlashRequest[K]) => setReq((r) => ({ ...r, [k]: v }));
  const check = async () => {
    setBusy(true);
    setErr(null);
    try {
      setPlan(await api.flashPlan(req));
    } catch (e) {
      setErr(asError(e).message);
    } finally {
      setBusy(false);
    }
  };
  const run = async () => {
    setBusy(true);
    try {
      setScript(await api.flashRun(req));
      toast({ kind: "info", title: t.flash.started, body: t.flash.startedHint });
    } catch (e) {
      setErr(asError(e).message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog
      open={open}
      onClose={onClose}
      wide
      title={t.flash.title}
      footer={
        <>
          <Button onClick={onClose}>{t.common.close}</Button>
          {info?.supported && (
            <Button busy={busy} onClick={() => void check()}>
              {t.flash.check}
            </Button>
          )}
          {plan && (
            <Button variant="primary" icon={<HardDriveDownload className="size-4" />} busy={busy} disabled={!req.password} onClick={() => void run()}>
              {t.flash.run}
            </Button>
          )}
        </>
      }
    >
      {!info ? (
        <Loader2 className="size-5 animate-spin text-muted" />
      ) : !info.supported ? (
        <p className="text-[13px] text-warn">{t.flash.unsupported}</p>
      ) : (
        <div className="space-y-3 text-[13px]">
          <p className="text-muted">{t.flash.intro}</p>
          <div className="flex items-center gap-2">
            {info.devices.length ? (
              <Badge tone="ok">{fill(t.flash.device, { model: info.devices.map((d) => d.model).join("، ") })}</Badge>
            ) : (
              <Badge tone="warn">{t.flash.noDevice}</Badge>
            )}
            <Button size="sm" variant="ghost" icon={<RefreshCw className="size-3.5" />} onClick={() => void refresh()}>
              {t.flash.rescan}
            </Button>
          </div>
          <Field label={t.flash.kit}>
            <div className="flex gap-2">
              <select className={inputCls} value={req.l4t_dir} onChange={(e) => set("l4t_dir", e.target.value)}>
                {info.kits.map((k) => (
                  <option key={k.path} value={k.path}>
                    {k.path} {k.release ? `(R${k.release})` : ""}
                  </option>
                ))}
              </select>
              <Button
                onClick={async () => {
                  const p = await api.pickFolder(t.flash.kit);
                  if (p) {
                    await refresh([p]);
                    set("l4t_dir", p);
                  }
                }}
              >
                …
              </Button>
            </div>
          </Field>
          {kit && (
            <div className="space-y-1 text-[12.5px]">
              {!kit.camera_driver && (
                <div className="flex gap-1.5 text-warn">
                  <CircleAlert className="mt-0.5 size-3.5 shrink-0" />
                  {t.flash.noCameraDriver}
                </div>
              )}
              {kit.rootfs_ownership_ok === false && (
                <div className="flex gap-1.5 text-crit">
                  <XCircle className="mt-0.5 size-3.5 shrink-0" />
                  {t.flash.rootfsOwner}
                </div>
              )}
              {!kit.release?.startsWith("36.4") && <div className="text-warn">{fill(t.flash.release, { r: kit.release ?? "?" })}</div>}
            </div>
          )}
          <div className="grid grid-cols-2 gap-3">
            <Field label={t.flash.conf}>
              <select className={inputCls} value={req.board_conf} onChange={(e) => set("board_conf", e.target.value)}>
                {(kit?.board_confs ?? [req.board_conf]).map((c) => (
                  <option key={c}>{c}</option>
                ))}
              </select>
            </Field>
            <Field label={t.flash.storage}>
              <Segmented<FlashStorage> value={req.storage} onChange={(v) => set("storage", v)} options={[{ value: "nvme", label: "NVMe" }, { value: "sd", label: "microSD" }, { value: "usb", label: "USB" }]} />
            </Field>
            <Field label={t.flash.hostname}>
              <input className={inputCls} dir="ltr" value={req.hostname} onChange={(e) => set("hostname", e.target.value)} />
            </Field>
            <Field label={t.flash.ip} hint={t.flash.ipHint}>
              <input className={inputCls} dir="ltr" value={req.ip_cidr} onChange={(e) => set("ip_cidr", e.target.value)} />
            </Field>
            <Field label={t.flash.user}>
              <input className={inputCls} dir="ltr" value={req.user} onChange={(e) => set("user", e.target.value)} />
            </Field>
            <Field label={t.flash.password}>
              <input type="password" className={inputCls} dir="ltr" value={req.password} onChange={(e) => set("password", e.target.value)} />
            </Field>
          </div>
          {plan && (
            <div className="space-y-1.5 rounded-lg border border-line p-3">
              {plan.warnings.map((w) => (
                <div key={w.code} className="flex gap-1.5 text-warn">
                  <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />
                  {t.flash.warnings[w.code] ?? w.message}
                </div>
              ))}
              <ol className="list-decimal ps-5 text-[12.5px] text-muted">
                {plan.steps.map((s) => (
                  <li key={s}>{s}</li>
                ))}
              </ol>
              <Mono className="block whitespace-pre-wrap text-[11.5px]">{plan.flash_command}</Mono>
            </div>
          )}
          {script && <div className="text-ok">{fill(t.flash.after, { ip: plan?.ip ?? "", user: req.user })}</div>}
          {err && <Mono className="block whitespace-pre-wrap text-[12px] text-crit">{err}</Mono>}
        </div>
      )}
    </Dialog>
  );
}
