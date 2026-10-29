import clsx from "clsx";
import { RefreshCw, Search } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { LogTail, Snapshot } from "../lib/types";
import { Badge, Button, Dialog, inputCls, Mono, Segmented, Switch } from "./ui";

function lineTone(l: string): string {
  if (/\b(ERROR|FATAL|terminate called|Segmentation|Traceback)\b|\/ERR\]/i.test(l)) return "text-crit";
  if (/\b(WARN|WARNING)\b|\/WRN\]/i.test(l)) return "text-warn";
  if (/Starting basir/.test(l)) return "text-accent font-semibold";
  return "text-fg/85";
}

/** The tail of a service's log (and of the running BASIR's own log), opened from a warning or the status page. */
export function LogDialog({ boardKey, snapshot, onClose }: { boardKey: string; snapshot: Snapshot; onClose: () => void }) {
  const { t, f, fill } = useI18n();
  const toast = useStore((s) => s.toast);
  const sources = useMemo(() => {
    const out: { label: string; path: string }[] = [];
    const rt = snapshot.report.runtime;
    if (rt?.log) out.push({ label: "basir.log", path: rt.log });
    for (const u of snapshot.report.services?.units ?? []) {
      if (u.stdout && u.load === "loaded" && !out.some((o) => o.path === u.stdout)) out.push({ label: (u.name ?? "").replace(".service", ""), path: u.stdout });
    }
    return out;
  }, [snapshot]);
  const [src, setSrc] = useState("");
  const [tail, setTail] = useState<LogTail | null>(null);
  const [busy, setBusy] = useState(false);
  const [follow, setFollow] = useState(false);
  const [q, setQ] = useState("");
  const path = src || sources[0]?.path || "";
  const load = useCallback(async () => {
    if (!path) return;
    setBusy(true);
    try {
      setTail(await api.tailLog(boardKey, path, 400));
    } catch (e) {
      toast({ kind: "error", title: asError(e).message });
    } finally {
      setBusy(false);
    }
  }, [boardKey, path, toast]);
  useEffect(() => {
    void load();
  }, [path]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    if (!follow) return;
    const id = window.setInterval(() => void load(), 3000);
    return () => window.clearInterval(id);
  }, [follow, load]);
  const lines = (tail?.lines ?? []).filter((l) => !q || l.toLowerCase().includes(q.toLowerCase()));
  return (
    <Dialog open wide onClose={onClose} title={t.status.serviceLog} footer={<Button variant="primary" onClick={onClose}>{t.common.close}</Button>}>
      <div className="mb-3 flex flex-wrap items-center gap-3">
        {sources.length > 1 && <Segmented value={path} onChange={setSrc} options={sources.map((o) => ({ value: o.path, label: o.label }))} />}
        <div className="relative">
          <Search className="pointer-events-none absolute start-2.5 top-2.5 size-4 text-dim" />
          <input className={clsx(inputCls, "w-56 ps-8")} placeholder={t.logs.filter} value={q} onChange={(e) => setQ(e.target.value)} />
        </div>
        <Switch checked={follow} onChange={setFollow} label={t.logs.follow} />
        <Button size="sm" icon={<RefreshCw className={clsx("size-3.5", busy && "animate-spin")} />} onClick={() => void load()}>
          {t.logs.load}
        </Button>
        {tail && (
          <Badge>
            {fill(t.logs.lines, { n: f.int(lines.length) })} · {f.bytes(tail.size ?? 0)}
          </Badge>
        )}
      </div>
      <div className="mb-1.5 text-[12px] text-dim">
        <Mono>{path || null}</Mono>
      </div>
      {lines.length === 0 ? (
        <div className="py-6 text-[13px] text-muted">{busy ? t.common.loading : t.logs.empty}</div>
      ) : (
        <div className="max-h-[56vh] overflow-auto rounded-lg border border-line bg-bg/60 py-2 font-mono text-[12px] leading-[1.65]" dir="ltr">
          {lines.map((l, i) => (
            <div key={i} className={clsx("whitespace-pre-wrap break-all px-3 hover:bg-raised", lineTone(l))}>
              {l}
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}
