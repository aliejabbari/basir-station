import clsx from "clsx";
import { CheckCircle2, CircleAlert, Loader2, MinusCircle, PlayCircle, TriangleAlert, XCircle } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { ActionOutcome, Check, HilPreflight, HilVerification, RecordingView } from "../lib/types";
import { Badge, Button, Dialog, Mono } from "./ui";

type Tone = "ok" | "warn" | "fail" | "none";

function Row({ tone, children }: { tone: Tone; children: React.ReactNode }) {
  const icon =
    tone === "ok" ? <CheckCircle2 className="mt-0.5 size-4 shrink-0 text-ok" /> : tone === "warn" ? <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warn" /> : tone === "fail" ? <XCircle className="mt-0.5 size-4 shrink-0 text-crit" /> : <MinusCircle className="mt-0.5 size-4 shrink-0 text-dim" />;
  return (
    <li className="flex items-start gap-2 text-[13px]">
      {icon}
      <span className="min-w-0 flex-1">{children}</span>
    </li>
  );
}

export function HilDialog({ boardKey, item, onClose }: { boardKey: string; item: RecordingView; onClose: () => void }) {
  const { t, f, fill } = useI18n();
  const requestAction = useStore((s) => s.requestAction);
  const configs = useStore((s) => s.boards[boardKey]?.snapshot?.configs);
  const runtimePkts = useStore((s) => s.boards[boardKey]?.snapshot?.report.runtime?.mohajer_pkts ?? 0);
  const serviceUp = useStore((s) => !!s.boards[boardKey]?.snapshot?.report.services?.units.find((u) => u.name === "basir-hil.service" && u.active === "active"));
  const a = item.analysis;
  const rec = item.entry;
  const [pre, setPre] = useState<HilPreflight | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [step, setStep] = useState<"setup" | "verify">("setup");
  const [ver, setVer] = useState<HilVerification | null>(null);
  const [verBusy, setVerBusy] = useState(false);
  const [cfgPath, setCfgPath] = useState("");

  useEffect(() => {
    let gone = false;
    api
      .hilPreflight(boardKey, rec.path)
      .then((p) => !gone && setPre(p))
      .catch((e) => !gone && setErr(asError(e).message));
    return () => {
      gone = true;
    };
  }, [boardKey, rec.path]);

  // the board keeps one serial HIL config: it is made from the flight config with this recording's frames
  const flight = configs?.flight ?? null;
  const hilName = configs?.hil?.name ?? "serial_hil_dataset.cfg";

  const checks = useMemo(() => {
    const out: { tone: Tone; text: string }[] = [];
    if (!a) return out;
    const usable = item.verdict.usable;
    out.push(
      usable >= a.rows * 0.95
        ? { tone: "ok", text: fill(t.hil.c.images, { n: f.int(usable) }) }
        : { tone: "warn", text: fill(t.hil.c.imagesPart, { n: f.int(usable), rows: f.int(a.rows) }) },
    );
    out.push(a.fc_lo != null && a.fc_hi != null ? { tone: "ok", text: fill(t.hil.c.counter, { lo: f.int(a.fc_lo), hi: f.int(a.fc_hi) }) } : { tone: "fail", text: t.hil.c.noCounter });
    if (pre) {
      const c = pre.coverage;
      if (!c || !c.has_position) {
        out.push({ tone: "none", text: t.hil.c.noTrack });
      } else {
        const under = c.points ? (100 * c.under) / c.points : 0;
        const worst = c.ring_worst_pct ?? 0;
        out.push(
          under >= 99.5
            ? { tone: "ok", text: fill(t.hil.c.mapOk, { pct: f.num(under, 1), worst: f.num(worst, 0) }) }
            : under > 0
              ? { tone: "warn", text: fill(t.hil.c.mapPart, { pct: f.num(under, 1) }) }
              : { tone: "fail", text: t.hil.c.mapNo },
        );
        if (!c.dem_path) out.push({ tone: "fail", text: t.hil.c.demNo });
        else if (!c.dem_box) out.push({ tone: "warn", text: t.hil.c.demUnread });
        else {
          const d = c.dem_points ? (100 * c.dem_valid) / c.dem_points : 0;
          out.push(d >= 99 ? { tone: "ok", text: fill(t.hil.c.demOk, { pct: f.num(d, 0) }) } : { tone: "warn", text: fill(t.hil.c.demPart, { pct: f.num(d, 0) }) });
        }
      }
    }
    if (serviceUp && runtimePkts > 0) out.push({ tone: "warn", text: t.hil.c.mohajerLive });
    return out;
  }, [a, pre, item.verdict.usable, serviceUp, runtimePkts, f, fill, t]);

  const runVerify = async (path: string) => {
    setVerBusy(true);
    setVer(null);
    try {
      setVer(await api.verifyHil(boardKey, path));
    } catch (e) {
      setVer({ ok: false, checks: [{ id: "service_running", state: "fail", params: { error: asError(e).message } }] });
    } finally {
      setVerBusy(false);
    }
  };

  const prepare = () => {
    requestAction(boardKey, { kind: "make_serial_hil", recording: rec.path, activate: true }, (out: ActionOutcome) => {
      const made = out.results.map((r) => r.detail as { path?: string; edited?: string; md5?: string }).find((d) => (d?.edited ?? d?.path ?? "").endsWith(".cfg"));
      const fallback = configs?.hil?.path ?? (flight ? `${flight.path.slice(0, flight.path.lastIndexOf("/"))}/${hilName}` : hilName);
      const path = made?.edited ?? made?.path ?? fallback;
      setCfgPath(path);
      setStep("verify");
      void runVerify(path);
    });
  };

  const verText = (c: Check): string => {
    const key = c.id === "mohajer_waiting" ? `mohajer_waiting.${c.state === "ok" ? "ok" : "warn"}` : c.id;
    return fill(t.hil.v[key] ?? key, { frames: f.int(Number(c.params.frames ?? 0)), packets: f.int(Number(c.params.packets ?? 0)) });
  };

  return (
    <Dialog
      open
      wide
      onClose={onClose}
      title={`${t.hil.title}: ${rec.name}`}
      footer={
        step === "setup" ? (
          <>
            <Button variant="ghost" onClick={onClose}>
              {t.common.cancel}
            </Button>
            <Button variant="primary" icon={<PlayCircle className="size-4" />} disabled={!a || !pre || !flight} onClick={prepare}>
              {t.hil.prepare}
            </Button>
          </>
        ) : (
          <>
            <Button variant="ghost" disabled={verBusy} onClick={() => void runVerify(cfgPath)}>
              {t.hil.retry}
            </Button>
            <Button variant="primary" onClick={onClose}>
              {t.hil.close}
            </Button>
          </>
        )
      }
    >
      {step === "setup" ? (
        <div className="space-y-4">
          <p className="text-[13px] text-muted">{t.hil.intro}</p>
          {err && (
            <div className="flex items-center gap-2 rounded-lg border border-crit/30 bg-crit-soft px-3 py-2 text-[13px] text-crit">
              <CircleAlert className="size-4" />
              {err}
            </div>
          )}
          <div className="rounded-lg border border-line bg-raised/50 px-3 py-2 text-[12.5px]">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-muted">{t.configs.hil}:</span>
              <Mono className="font-semibold">{hilName}</Mono>
              <span className="text-dim">←</span>
              {flight ? (
                <>
                  <Mono>{flight.name}</Mono>
                  {flight.label ? <Badge tone="accent">{fill(t.hil.baseLabel, { label: flight.label })}</Badge> : <Badge tone="warn">{t.software.unlabeled}</Badge>}
                </>
              ) : (
                <span className="text-warn">{t.configs.noFlight}</span>
              )}
            </div>
            {flight && <p className="mt-1 text-dim">{fill(t.configs.fromFlight, { flight: flight.name })}</p>}
            {flight && !flight.label && <p className="mt-1 text-warn">{t.hil.baseNoLabel}</p>}
          </div>
          <div>
            <div className="mb-2 text-[12.5px] font-semibold text-muted">{t.hil.before}</div>
            {!a ? (
              <div className="flex items-center gap-2 text-[13px] text-muted">
                <Loader2 className="size-4 animate-spin" />
                {t.recordings.reading}
              </div>
            ) : (
              <ul className="space-y-1.5">
                {checks.map((c, i) => (
                  <Row key={i} tone={c.tone}>
                    {c.text}
                  </Row>
                ))}
                {!pre && !err && (
                  <Row tone="none">
                    <span className="text-muted">{t.hil.checking}</span>
                  </Row>
                )}
              </ul>
            )}
          </div>
        </div>
      ) : (
        <div className="space-y-4">
          <div className="text-[13px] font-semibold text-muted">{t.hil.verifyTitle}</div>
          {verBusy || !ver ? (
            <div className="flex items-center gap-2 py-6 text-[13px] text-muted">
              <Loader2 className="size-4 animate-spin" />
              {t.hil.verifying}
            </div>
          ) : (
            <>
              <ul className="space-y-1.5">
                {ver.checks.map((c) => (
                  <Row key={c.id} tone={c.state === "ok" ? "ok" : c.state === "warn" ? "warn" : "fail"}>
                    {verText(c)}
                    {c.id === "no_errors" && c.state === "fail" && typeof c.params.last === "string" && (
                      <div className="mt-0.5 text-[11.5px] text-crit">
                        <bdi className="mono">{c.params.last}</bdi>
                      </div>
                    )}
                  </Row>
                ))}
              </ul>
              <div className={clsx("rounded-lg border px-3 py-2.5 text-[13.5px] font-semibold", ver.ok ? "border-ok/30 bg-ok-soft text-ok" : "border-crit/30 bg-crit-soft text-crit")}>
                {ver.ok ? t.hil.done : t.hil.failed}
              </div>
              {ver.ok && <p className="text-[12.5px] text-muted">{t.hil.after}</p>}
            </>
          )}
          <div className="text-[12px] text-dim">
            <Mono copy>{cfgPath}</Mono>
          </div>
        </div>
      )}
    </Dialog>
  );
}
