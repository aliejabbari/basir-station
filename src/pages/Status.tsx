import clsx from "clsx";
import {
  Camera,
  CheckCircle2,
  ChevronDown,
  Clock,
  Cpu,
  Fan,
  HardDrive,
  HelpCircle,
  MemoryStick,
  PlugZap,
  RotateCw,
  ScanLine,
  ScrollText,
  Square,
  Play,
  Thermometer,
  TriangleAlert,
  Usb,
  XCircle,
  Zap,
} from "lucide-react";
import { useState } from "react";

import { GaugeTile, level } from "../components/Gauge";
import { LogDialog } from "../components/LogViewer";
import { Badge, BidiText, Button, Card, KV, Mono, Td, Th } from "../components/ui";
import { WarningList } from "../components/WarningList";
import { useI18n } from "../i18n";
import { baseName } from "../lib/format";
import { fixFor } from "../lib/fixes";
import { useBoard, useStore } from "../lib/store";
import type { Action, Check, Snapshot } from "../lib/types";

function CheckIcon({ state }: { state: Check["state"] }) {
  if (state === "ok") return <CheckCircle2 className="size-[18px] shrink-0 text-ok" />;
  if (state === "warn") return <TriangleAlert className="size-[18px] shrink-0 text-warn" />;
  if (state === "fail") return <XCircle className="size-[18px] shrink-0 text-crit" />;
  return <HelpCircle className="size-[18px] shrink-0 text-dim" />;
}

/** What the station can do about a failing or doubtful check, in one click. */
function checkFix(c: Check, s: Snapshot): { label: string; action: Action } | null {
  if (c.id === "service" && c.state !== "ok" && c.params.installed !== false) {
    const up = c.params.active === true;
    return { label: up ? "restart" : "start", action: { kind: "service", unit: "basir-hil.service", op: up ? "restart" : "start" } };
  }
  if (c.id === "power" && c.state === "warn" && typeof c.params.best === "string") return { label: "power", action: { kind: "set_power_mode", mode: c.params.best } };
  if (c.id === "clock" && c.state === "warn") return { label: "clock", action: { kind: "set_clock" } };
  // more than the two configs in the active build: set the rest aside (never deleted)
  if (c.id === "configs" && c.state === "warn" && Number(c.params.extras ?? 0) > 0 && typeof c.params.build === "string") return { label: "tidy", action: { kind: "tidy_configs", builds: [c.params.build] } };
  void s;
  return null;
}

function VerdictCard({ s, boardKey, onLog }: { s: Snapshot; boardKey: string; onLog: () => void }) {
  const { t, f } = useI18n();
  const requestAction = useStore((st) => st.requestAction);
  const r = s.readiness;
  const unit = s.report.services?.units.find((u) => u.name === "basir-hil.service" && u.load === "loaded");
  const id = s.report.identity;
  const tone = r.state === "ready" ? "ok" : r.state === "attention" ? "warn" : r.state === "blocked" ? "crit" : "neutral";
  const Icon = r.state === "ready" ? CheckCircle2 : r.state === "attention" ? TriangleAlert : r.state === "blocked" ? XCircle : HelpCircle;
  return (
    <div className={clsx("rounded-2xl border p-5", tone === "ok" ? "border-ok/35 bg-ok-soft" : tone === "warn" ? "border-warn/35 bg-warn-soft" : tone === "crit" ? "border-crit/40 bg-crit-soft" : "border-line bg-card")}>
      <div className="flex flex-wrap items-center gap-4">
        <div className={clsx("flex size-14 items-center justify-center rounded-2xl", tone === "ok" ? "bg-ok/15 text-ok" : tone === "warn" ? "bg-warn/15 text-warn" : tone === "crit" ? "bg-crit/15 text-crit" : "bg-raised text-muted")}>
          <Icon className="size-8" />
        </div>
        <div className="min-w-0 flex-1">
          <div className={clsx("text-[24px] font-bold leading-tight", tone === "ok" ? "text-ok" : tone === "warn" ? "text-warn" : tone === "crit" ? "text-crit" : "text-fg")}>{t.status.verdict[r.state]}</div>
          <div className="mt-0.5 text-[13px] text-muted">
            {t.status.hint[r.state]}
            {id?.hostname && (
              <>
                {" "}
                <span className="text-dim">
                  · <bdi className="mono">{id.hostname}</bdi>
                  {id.serial && <bdi className="mono"> …{id.serial.slice(-4)}</bdi>}
                </span>
              </>
            )}
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          {unit && (
            <>
              {unit.active === "active" ? (
                <>
                  <Button size="sm" icon={<RotateCw className="size-3.5" />} onClick={() => requestAction(boardKey, { kind: "service", unit: "basir-hil.service", op: "restart" })}>
                    {t.status.restart}
                  </Button>
                  <Button size="sm" variant="ghost" icon={<Square className="size-3.5" />} onClick={() => requestAction(boardKey, { kind: "service", unit: "basir-hil.service", op: "stop" })}>
                    {t.status.stop}
                  </Button>
                </>
              ) : (
                <Button size="sm" variant="primary" icon={<Play className="size-3.5" />} onClick={() => requestAction(boardKey, { kind: "service", unit: "basir-hil.service", op: "start" })}>
                  {t.status.start}
                </Button>
              )}
            </>
          )}
          <Button size="sm" icon={<ScrollText className="size-3.5" />} onClick={onLog}>
            {t.status.serviceLog}
          </Button>
        </div>
      </div>
      <div className="mt-1 hidden text-[12px] text-dim">{f.date(s.at_unix)}</div>
    </div>
  );
}

function Checks({ s, boardKey }: { s: Snapshot; boardKey: string }) {
  const i18n = useI18n();
  const { t } = i18n;
  const requestAction = useStore((st) => st.requestAction);
  const [showUnknown, setShowUnknown] = useState(false);
  const checks = s.readiness.checks;
  const known = checks.filter((c) => c.state !== "unknown");
  const unknown = checks.filter((c) => c.state === "unknown");
  const list = showUnknown ? checks : known;
  return (
    <Card title={t.status.checks}>
      <ul className="divide-y divide-line/60">
        {list.map((c) => {
          const fix = checkFix(c, s);
          return (
            <li key={c.id} className="flex items-start gap-3 py-2.5">
              <CheckIcon state={c.state} />
              <div className="w-32 shrink-0 text-[13px] font-medium">{i18n.checkTitle(c.id, c.params)}</div>
              <div className="min-w-0 flex-1 text-[13px] text-muted">
                <BidiText text={i18n.checkText(c)} />
              </div>
              {fix && (
                <Button size="sm" onClick={() => requestAction(boardKey, fix.action)}>
                  {fix.label === "power" ? i18n.fill(t.status.fixPower, { mode: String(c.params.best) }) : fix.label === "clock" ? t.status.fixClock : fix.label === "tidy" ? t.status.fixTidy : fix.label === "restart" ? t.status.restart : t.status.start}
                </Button>
              )}
            </li>
          );
        })}
      </ul>
      {unknown.length > 0 && (
        <button className="mt-2 text-[12px] text-dim hover:text-fg" onClick={() => setShowUnknown(!showUnknown)}>
          {showUnknown ? "−" : "+"} {unknown.length}
        </button>
      )}
    </Card>
  );
}

function Technical({ s }: { s: Snapshot }) {
  const { t, f } = useI18n();
  const board = useBoard();
  const h = s.health;
  const d = h.root_disk;
  const diskFree = d ? (100 * d.avail) / Math.max(d.total, 1) : null;
  const hist = {
    cpu: board?.history.map((p) => p.cpu) ?? [],
    gpu: board?.history.map((p) => p.gpu) ?? [],
    mem: board?.history.map((p) => p.mem) ?? [],
    temp: board?.history.map((p) => p.temp) ?? [],
    power: board?.history.map((p) => p.power) ?? [],
  };
  const id = s.report.identity;
  const ps = s.report.processes?.watched ?? [];
  const up = id?.uptime_s ?? 0;
  const mainPid = s.report.services?.units.find((u) => u.name === "basir-hil.service")?.main_pid;
  const dev = s.report.devices;
  const sw = id?.software;
  const hh = s.report.health;
  const ifs = id?.interfaces.filter((i) => !i.virtual && i.ipv4.length) ?? [];
  return (
    <div className="space-y-4 pt-2">
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-3 2xl:grid-cols-6">
        <GaugeTile icon={<Cpu className="size-3.5" />} label={t.status.cpu} value={h.cpu_pct} display={f.pct(h.cpu_pct)} sub={hh ? `${f.int(hh.cpu_count)} × ${f.num((hh.cpu_max_freq_khz ?? 0) / 1e6, 2)} GHz` : undefined} tone={level(h.cpu_pct, 90, 98)} history={hist.cpu} />
        <GaugeTile icon={<ScanLine className="size-3.5" />} label={t.status.gpu} value={h.gpu_load_pct} display={f.pct(h.gpu_load_pct)} sub={h.gpu_freq_mhz ? `${f.int(h.gpu_freq_mhz)} MHz` : undefined} tone="accent" history={hist.gpu} />
        <GaugeTile icon={<MemoryStick className="size-3.5" />} label={t.status.memory} value={h.mem_used_pct} display={f.pct(h.mem_used_pct)} sub={h.mem_avail_mb != null ? `${f.bytes(h.mem_avail_mb * 1048576)} ${t.status.free}` : undefined} tone={level(h.mem_used_pct, 88, 94)} history={hist.mem} />
        <GaugeTile icon={<Thermometer className="size-3.5" />} label={t.status.temperature} value={h.max_temp_c} max={105} display={f.temp(h.max_temp_c)} sub={h.hottest_zone ?? undefined} tone={level(h.max_temp_c, 80, 92)} history={hist.temp} />
        <GaugeTile icon={<Zap className="size-3.5" />} label={t.status.powerDraw} value={h.power_w} max={25} display={h.power_w != null ? `${f.num(h.power_w, 1)} W` : "—"} sub="VDD_IN" tone="info" history={hist.power} />
        <GaugeTile icon={<HardDrive className="size-3.5" />} label={t.status.disk} value={d ? d.used_pct : null} display={d ? f.bytes(d.avail) : "—"} sub={d ? `${t.status.free} · ${d.kind}` : undefined} tone={diskFree == null ? "accent" : diskFree < 3 ? "crit" : diskFree < 10 ? "warn" : "ok"} />
      </div>
      <div className="grid grid-cols-1 gap-4 xl:grid-cols-2">
        <Card title={t.status.processes} pad={false}>
          {ps.length === 0 ? (
            <div className="p-4 text-[13px] text-muted">{t.status.noProcesses}</div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full">
                <thead className="border-b border-line">
                  <tr>
                    <Th>{t.status.pid}</Th>
                    <Th>{t.common.name}</Th>
                    <Th>{t.status.started}</Th>
                    <Th>{t.status.rss}</Th>
                    <Th>{t.status.devicesHeld}</Th>
                  </tr>
                </thead>
                <tbody>
                  {ps.map((p) => (
                    <tr key={p.pid} className="border-b border-line/60 last:border-0">
                      <Td>
                        <span className="flex items-center gap-1.5">
                          <Mono>{String(p.pid)}</Mono>
                          {p.pid === mainPid && <Badge tone="ok">basir-hil</Badge>}
                        </span>
                      </Td>
                      <Td>
                        <div className="font-medium">{p.comm === "python3" ? baseName(p.cmdline.split(" ").find((x) => x.endsWith(".py")) ?? p.comm) : p.comm}</div>
                      </Td>
                      <Td className="text-muted">{up ? f.duration(up - p.start_s) : "—"}</Td>
                      <Td className="text-muted">{p.rss_kb != null ? f.bytes(p.rss_kb * 1024) : "—"}</Td>
                      <Td>
                        <div className="flex flex-wrap gap-1">
                          {p.devices.filter((x) => !x.startsWith("/dev/pts/")).map((x) => (
                            <Badge key={x} tone="accent">
                              <bdi className="mono">{x.replace("/dev/", "")}</bdi>
                            </Badge>
                          ))}
                        </div>
                      </Td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </Card>
        <Card title={t.status.software} icon={<PlugZap className="size-4" />}>
          <dl className="divide-y divide-line/60">
            <KV k={t.status.model}>
              <span className="text-[12.5px] text-muted">{id?.model?.replace("NVIDIA Jetson ", "") ?? "—"}</span>
            </KV>
            <KV k="L4T">
              <Mono>{id?.l4t ? `R${id.l4t}` : null}</Mono>
            </KV>
            <KV k="TensorRT">
              <Mono>{sw?.tensorrt.at(-1) ?? null}</Mono>
            </KV>
            <KV k="CUDA">
              <Mono>{sw?.cuda_default ?? sw?.cuda.at(-1) ?? null}</Mono>
            </KV>
            <KV k="OpenCV">
              <Mono>{sw?.opencv.join(", ") || null}</Mono>
            </KV>
            <KV k={t.status.uptime}>{f.duration(id?.uptime_s)}</KV>
            <KV k={t.status.clock}>
              <span className="text-muted">{f.date(id?.time_unix)}</span>
            </KV>
            <KV k={t.status.network}>
              <span className="flex flex-col items-end gap-0.5">{ifs.length === 0 ? "—" : ifs.map((i) => <Mono key={i.name}>{`${i.name} ${i.ipv4[0]}${i.speed_mbps ? ` · ${i.speed_mbps} Mb/s` : ""}`}</Mono>)}</span>
            </KV>
            <KV k={t.status.serialPort}>
              <span className="flex flex-wrap justify-end gap-1">{dev?.serial.length ? dev.serial.map((x) => <Badge key={x.path}><bdi className="mono">{x.path.replace("/dev/", "")}</bdi></Badge>) : "—"}</span>
            </KV>
            <KV k={t.status.camera}>
              <span className="flex items-center justify-end gap-1.5 text-[12.5px] text-muted">
                <Camera className="size-3.5" />
                {dev?.video.filter((v) => v.exists).map((v) => v.name ?? v.path).join("، ") || "—"}
              </span>
            </KV>
            <KV k="USB">
              <span className="flex items-center justify-end gap-1.5 text-[12.5px] text-muted">
                <Usb className="size-3.5" />
                {dev?.usb.map((u) => u.product ?? u.id).join("، ") || "—"}
              </span>
            </KV>
            <KV k={t.status.fan}>
              <span className="flex items-center justify-end gap-1.5 text-muted">
                <Fan className="size-3.5" />
                {hh?.fan.rpm != null ? `${f.int(hh.fan.rpm)} ${t.status.rpm}` : "—"}
              </span>
            </KV>
          </dl>
        </Card>
      </div>
    </div>
  );
}

/** BASIR or the camera logger alone: the two share MOHAJER's UART and the camera, so one runs. */
function ModeCard({ s, boardKey }: { s: Snapshot; boardKey: string }) {
  const { t } = useI18n();
  const requestAction = useStore((st) => st.requestAction);
  const units = s.report.services?.units ?? [];
  const has = (n: string) => units.some((u) => u.name === n && u.load === "loaded");
  if (!has("camera_logger.service") || !has("basir-hil.service")) return null;
  const opts = [
    { value: "hil" as const, label: t.mode.hil, hint: t.mode.hilHint },
    { value: "logger" as const, label: t.mode.logger, hint: t.mode.loggerHint },
  ];
  return (
    <Card>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <div className="text-[13px] text-muted">{t.mode.title}</div>
          <div className="mt-0.5 text-[16px] font-semibold">{s.mode === "logger" ? t.mode.logger : s.mode === "hil" ? t.mode.hil : t.mode.none}</div>
        </div>
        <div className="flex flex-wrap gap-2">
          {opts.map((o) => (
            <Button
              key={o.value}
              size="sm"
              variant={s.mode === o.value ? "primary" : "secondary"}
              disabled={s.mode === o.value}
              title={o.hint}
              onClick={() => requestAction(boardKey, { kind: "set_mode", mode: o.value })}
            >
              {o.label}
            </Button>
          ))}
        </div>
      </div>
      <p className="mt-2 text-[12px] text-dim">{t.mode.note}</p>
    </Card>
  );
}

export default function StatusPage() {
  const { t } = useI18n();
  const board = useBoard();
  const requestAction = useStore((s) => s.requestAction);
  const [log, setLog] = useState(false);
  const [more, setMore] = useState(false);
  if (!board?.snapshot) return null;
  const s = board.snapshot;
  return (
    <div className="space-y-5">
      <VerdictCard s={s} boardKey={board.key} onLog={() => setLog(true)} />
      <ModeCard s={s} boardKey={board.key} />
      <div className="grid grid-cols-1 gap-5 xl:grid-cols-[1.15fr_1fr]">
        <Checks s={s} boardKey={board.key} />
        <Card title={t.status.warnings}>
          <WarningList warnings={s.warnings} fix={(w) => fixFor(w, s)} onFix={(a) => requestAction(board.key, a)} />
        </Card>
      </div>
      <div>
        <button className="flex items-center gap-1.5 text-[13px] font-medium text-muted hover:text-fg" onClick={() => setMore(!more)} aria-expanded={more}>
          <ChevronDown className={clsx("size-4 transition-transform", more && "rotate-180")} />
          <Clock className="size-4" />
          {t.status.technical}
        </button>
        {more && <Technical s={s} />}
      </div>
      {log && <LogDialog boardKey={board.key} snapshot={s} onClose={() => setLog(false)} />}
    </div>
  );
}
