import clsx from "clsx";
import { CheckCircle2, Download, FolderOpen, Loader2, ShieldCheck, X, XCircle } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { CopyPreset, RecordingView } from "../lib/types";
import { Button, Dialog, Field, inputCls, Segmented } from "./ui";

/** The copy queue, docked at the bottom corner while anything is in it. */
export function DownloadsDock() {
  const { t, f, fill } = useI18n();
  const downloads = useStore((s) => s.downloads);
  const dismiss = useStore((s) => s.dismissDownload);
  const list = Object.values(downloads);
  if (!list.length) return null;
  return (
    <div className="fixed bottom-4 start-[216px] z-[55] w-[min(420px,calc(100vw-240px))] space-y-2">
      {list.map((d) => {
        const verifying = d.state === "verifying";
        const active = d.state === "listing" || d.state === "copying" || verifying;
        const pct = verifying && d.verify_total > 0 ? (100 * d.verify_done) / d.verify_total : d.bytes_total > 0 ? (100 * d.bytes_done) / d.bytes_total : d.state === "done" ? 100 : 0;
        return (
          <div key={d.id} className={clsx("enter rounded-xl border bg-card p-3 shadow-xl", d.state === "failed" ? "border-crit/40" : d.state === "done" ? "border-ok/40" : "border-line")}>
            <div className="flex items-center gap-2">
              {active ? <Loader2 className="size-4 animate-spin text-accent" /> : d.state === "done" ? <CheckCircle2 className="size-4 text-ok" /> : <XCircle className="size-4 text-crit" />}
              <bdi className="mono min-w-0 flex-1 truncate text-[12.5px]">{d.label}</bdi>
              <button className="text-dim hover:text-fg" title={active ? t.copy.cancel : t.copy.dismiss} onClick={() => (active ? void api.cancelDownload(d.id) : dismiss(d.id))}>
                <X className="size-4" />
              </button>
            </div>
            <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-raised">
              <div className={clsx("h-full rounded-full transition-all", d.state === "failed" ? "bg-crit" : d.state === "done" ? "bg-ok" : verifying ? "bg-info" : "bg-accent")} style={{ width: `${Math.max(2, pct)}%` }} />
            </div>
            <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2 text-[11.5px] text-muted">
              <span>
                {t.copy.states[d.state]} · {f.bytes(d.bytes_done)} / {f.bytes(d.bytes_total)} · {fill(t.copy.files, { done: f.int(d.files_done), total: f.int(d.files_total) })}
              </span>
              {d.state === "copying" && d.rate_bps > 0 && (
                <span>
                  {f.bytes(d.rate_bps)}/s{d.eta_s != null ? ` · ${f.duration(d.eta_s)}` : ""}
                </span>
              )}
              {d.state === "done" && d.dest && (
                <button className="flex items-center gap-1 text-accent hover:underline" onClick={() => void api.openPath(d.dest)}>
                  <FolderOpen className="size-3.5" />
                  {t.copy.openFolder}
                </button>
              )}
            </div>
            {d.state === "done" && d.verified && (
              <div className="mt-1.5 flex items-center gap-1.5 text-[12px] text-ok">
                <ShieldCheck className="size-4" />
                {fill(t.copy.verified, { n: f.int(d.verify_total) })}
              </div>
            )}
            {d.state === "failed" && d.verified === false && <div className="mt-1.5 text-[12px] font-medium text-crit">{t.copy.notVerified}</div>}
            {d.error && (
              <div className="mt-1 text-[11.5px] text-crit">
                <bdi className="mono">{d.error}</bdi>
              </div>
            )}
            {d.mismatches.length > 0 && (
              <ul className="mt-1 max-h-20 overflow-auto text-[11px] text-dim">
                {d.mismatches.map((m) => (
                  <li key={m}>
                    <bdi className="mono">{m}</bdi>
                  </li>
                ))}
              </ul>
            )}
          </div>
        );
      })}
    </div>
  );
}

/** Where to save the chosen recordings, what to take of them, and how fast. */
export function CopyDialog({ boardKey, items, onClose }: { boardKey: string; items: RecordingView[]; onClose: () => void }) {
  const { t, f, fill } = useI18n();
  const toast = useStore((s) => s.toast);
  const track = useStore((s) => s.trackDownload);
  const [dest, setDest] = useState("");
  const [preset, setPreset] = useState<CopyPreset>("all");
  const [rate, setRate] = useState("0");
  const [busy, setBusy] = useState(false);
  const label = items.length === 1 ? items[0].entry.name : fill(t.copy.titleMany, { n: f.int(items.length) });
  const images = items.reduce((a, i) => a + i.entry.images, 0);
  useEffect(() => {
    void api.defaultDownloadDir(boardKey).then(setDest).catch(() => setDest(""));
  }, [boardKey]);
  const start = async () => {
    setBusy(true);
    try {
      const id = await api.startDownload(boardKey, items.map((i) => i.entry.path), dest, preset, Number(rate));
      track(id, label, boardKey);
      onClose();
    } catch (e) {
      toast({ kind: "error", title: t.copy.failed, body: asError(e).message });
    } finally {
      setBusy(false);
    }
  };
  const presets: CopyPreset[] = ["all", "no_images", "mohajer"];
  return (
    <Dialog
      open
      onClose={onClose}
      title={items.length === 1 ? fill(t.copy.title, { name: label }) : label}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t.common.cancel}
          </Button>
          <Button variant="primary" busy={busy} disabled={!dest} icon={<Download className="size-4" />} onClick={() => void start()}>
            {t.copy.start}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        <Field label={t.copy.dest}>
          <div className="flex gap-2">
            <input className={clsx(inputCls, "mono")} dir="ltr" value={dest} onChange={(e) => setDest(e.target.value)} />
            {api.kind === "tauri" && (
              <Button
                onClick={async () => {
                  const p = await api.pickFolder(t.copy.dest, dest || undefined);
                  if (p) setDest(p);
                }}
              >
                {t.board.browse}
              </Button>
            )}
          </div>
        </Field>
        <div>
          <span className="mb-1.5 block text-[12.5px] font-medium text-muted">{t.copy.what}</span>
          <div className="space-y-1.5">
            {presets.map((p) => (
              <button
                key={p}
                type="button"
                onClick={() => setPreset(p)}
                className={clsx("flex w-full items-start gap-3 rounded-lg border px-3 py-2.5 text-start transition-colors", preset === p ? "border-accent bg-accent-soft" : "border-line bg-raised hover:border-line-strong")}
              >
                <span className={clsx("mt-1 size-3.5 shrink-0 rounded-full border-2", preset === p ? "border-accent bg-accent" : "border-line-strong")} />
                <span>
                  <span className="block text-[13.5px] font-medium">{t.copy.presets[p].t}</span>
                  <span className="block text-[12px] text-muted">
                    {t.copy.presets[p].d}
                    {p === "all" && images > 0 && ` (${f.int(images)} ${t.recordings.images})`}
                  </span>
                </span>
              </button>
            ))}
          </div>
        </div>
        <div>
          <span className="mb-1 block text-[12.5px] font-medium text-muted">{t.copy.speed}</span>
          <Segmented
            value={rate}
            onChange={setRate}
            options={[
              { value: "0", label: t.copy.unlimited },
              { value: String(10 * 1024 * 1024), label: "10 MB/s" },
              { value: String(2 * 1024 * 1024), label: "2 MB/s" },
            ]}
          />
          <p className="mt-1 text-[12px] text-dim">{t.copy.speedNote}</p>
        </div>
        <p className="flex items-start gap-2 rounded-lg bg-raised px-3 py-2 text-[12px] text-muted">
          <ShieldCheck className="mt-0.5 size-4 shrink-0 text-ok" />
          {t.copy.safe}
        </p>
      </div>
    </Dialog>
  );
}
