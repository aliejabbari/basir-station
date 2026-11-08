import clsx from "clsx";
import { ChevronDown, CircleAlert, CircleDot, Copy, FolderClock, Image as ImageIcon, ImageOff, Loader2, Plane, PlaneLanding, PlayCircle, Radar, Star, Trash2, TriangleAlert } from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { CopyDialog } from "../components/Downloads";
import { HilDialog } from "../components/HilDialog";
import { Badge, BidiText, Button, EmptyState, Mono, Switch } from "../components/ui";
import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useBoard, useStore } from "../lib/store";
import type { DirSize, Quality, RecordingRoot, RecordingView, Snapshot } from "../lib/types";

const AUTO_READ = 6;

/** Recordings being written now: BASIR's run folder, the logger's session, the recording a running HIL replays. */
function busyRecordings(s: Snapshot, all: RecordingView[]): Set<string> {
  const out = new Set<string>();
  const active = (n: string) => (s.report.services?.units ?? []).some((u) => u.name === n && u.active === "active");
  if (active("basir-hil.service")) {
    const rd = s.report.runtime?.run_dir;
    if (rd) out.add(rd);
    const cfg = (s.report.builds?.builds ?? []).flatMap((b) => b.configs).find((c) => c.path === s.active?.config_real);
    for (const k of ["data.file", "data.images_dir"]) {
      const v = cfg?.kv?.[k];
      if (v) for (const i of all) if (v === i.entry.path || v.startsWith(`${i.entry.path}/`)) out.add(i.entry.path);
    }
  }
  const lg = s.report.logger;
  if (lg?.active && lg.session) out.add(lg.session);
  return out;
}

/** Saved images of a recording: the day camera's and the thermal camera's. */
function imagesOf(v: RecordingView): number {
  return (v.entry.images ?? 0) + (v.entry.ir_images ?? 0);
}

function qualityTone(q: Quality): "ok" | "warn" | "crit" | "neutral" {
  return q === "complete" ? "ok" : q === "missing_images" ? "warn" : q === "images_only" || q === "empty" ? "crit" : "neutral";
}

function Stat({ label, value, sub }: { label: string; value: React.ReactNode; sub?: React.ReactNode }) {
  return (
    <div className="min-w-0">
      <div className="text-[11.5px] text-dim">{label}</div>
      <div className="text-[14px] font-semibold leading-6">{value}</div>
      {sub && <div className="text-[11.5px] text-muted">{sub}</div>}
    </div>
  );
}

function Card({
  v,
  reading,
  clockBad,
  selected,
  size,
  busy,
  onSelect,
  onRead,
  onCopy,
  onHil,
}: {
  v: RecordingView;
  reading: boolean;
  clockBad: boolean;
  selected: boolean;
  size: DirSize | undefined;
  busy: boolean;
  onSelect: (on: boolean) => void;
  onRead: () => void;
  onCopy: () => void;
  onHil: () => void;
}) {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const [open, setOpen] = useState(false);
  const e = v.entry;
  const a = v.analysis;
  const vd = v.verdict;
  const w = a?.window ?? null;
  const rows = a?.rows ?? 0;
  const approx = w?.basis === "imu";
  return (
    <div className={clsx("rounded-xl border bg-card transition-colors", v.recommended ? "border-accent/50" : selected ? "border-accent/35" : "border-line")}>
      <div className="flex items-start gap-3 p-4">
        <input type="checkbox" className="mt-1.5 size-4 accent-[var(--c-accent)]" checked={selected} onChange={(ev) => onSelect(ev.target.checked)} aria-label={e.name} />
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <Mono className="text-[14px] font-semibold">{e.name}</Mono>
            <Badge>{t.recordings.kinds[e.kind] ?? e.kind}</Badge>
            {imagesOf(v) > 0 ? (
              <Badge tone="info">
                <ImageIcon className="size-3" />
                {t.ux.recs.withImages}
              </Badge>
            ) : (
              <Badge>
                <ImageOff className="size-3" />
                {t.ux.recs.noImages}
              </Badge>
            )}
            {busy && (
              <Badge tone="warn" title={t.ux.recs.busyTip}>
                <CircleDot className="size-3 pulse" />
                {t.ux.recs.busy}
              </Badge>
            )}
            {v.recommended && (
              <Badge tone="accent" title={t.recordings.recommendedTip}>
                <Star className="size-3" />
                {t.recordings.recommended}
              </Badge>
            )}
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-1.5">
            {vd.analyzed ? (
              <>
                <Badge tone={vd.flew ? "ok" : "neutral"} className="px-2 py-1 text-[12.5px]">
                  {vd.flew ? <Plane className="size-3.5" /> : <PlaneLanding className="size-3.5" />}
                  {vd.flew ? t.recordings.flew : t.recordings.ground}
                </Badge>
                <Badge tone={qualityTone(vd.quality)} className="px-2 py-1 text-[12.5px]">
                  {t.recordings.quality[vd.quality]}
                </Badge>
                {vd.position !== "unknown" && <Badge tone={vd.position === "yes" ? "ok" : vd.position === "partial" ? "warn" : "neutral"}>{t.recordings.position[vd.position]}</Badge>}
                <Badge tone={vd.hil_ready ? "accent" : "neutral"}>{vd.hil_ready ? t.recordings.hilReady : t.recordings.hilNo}</Badge>
              </>
            ) : a?.error ? (
              <Badge>{t.recordings.noFrames}</Badge>
            ) : reading ? (
              <span className="flex items-center gap-1.5 text-[12.5px] text-muted">
                <Loader2 className="size-4 animate-spin text-accent" />
                {t.recordings.reading}
              </span>
            ) : (
              <>
                <Badge>{t.recordings.notRead}</Badge>
                <Button size="sm" icon={<Radar className="size-3.5" />} onClick={onRead}>
                  {t.recordings.read}
                </Button>
              </>
            )}
          </div>
          <div className="mt-3 grid grid-cols-2 gap-x-6 gap-y-2 sm:grid-cols-3 lg:grid-cols-5">
            <Stat label={t.recordings.images} value={f.int(e.images)} sub={a && rows > 0 && e.images < rows ? `${f.int(rows)} ${t.recordings.frames}` : undefined} />
            <Stat label={t.ux.recs.size} value={size ? `${size.complete ? "" : "≥ "}${f.bytes(size.bytes)}` : <span className="text-[12px] font-normal text-dim">{t.ux.recs.measuring}</span>} />
            {(e.ir_images ?? 0) > 0 && <Stat label={t.recordings.irImages} value={f.int(e.ir_images ?? 0)} />}
            {a && <Stat label={t.recordings.duration} value={f.minutes(a.minutes * 60)} sub={a.t0 ? <span className={clsx(clockBad && "line-through decoration-warn/50")} title={t.recordings.dateTip}>{f.date(a.t0)}</span> : undefined} />}
            {w && <Stat label={t.recordings.takeoff} value={<span>{approx && "≈ "}{f.hms(w.takeoff_s)}</span>} sub={fill("{a} {b}", { a: t.recordings.flight, b: f.minutes(w.flight_s) })} />}
            {w && a && <Stat label={t.recordings.after} value={f.minutes(Math.max(0, a.minutes * 60 - w.takeoff_s))} />}
            {a && a.packet_rows > 0 && <Stat label={t.recordings.packets} value={f.int(a.packet_rows)} />}
          </div>
          {vd.notes.length > 0 && (
            <ul className="mt-3 space-y-1">
              {vd.notes.slice(0, open ? 9 : 2).map((n, i) => (
                <li key={i} className="flex items-start gap-1.5 text-[12.5px] text-muted">
                  <TriangleAlert className={clsx("mt-0.5 size-3.5 shrink-0", n.code === "stopped_early" || n.code === "images_missing" ? "text-warn" : "text-dim")} />
                  <BidiText text={i18n.verdictNote(n)} />
                </li>
              ))}
            </ul>
          )}
          {open && a && (
            <div className="mt-3 space-y-1.5 rounded-lg bg-raised/60 p-3 text-[12.5px] text-muted">
              {a.evidence.length > 0 && (
                <div>
                  <span className="font-medium text-fg/80">{t.recordings.evidenceTitle}: </span>
                  {a.evidence.map((x) => t.recordings.evidence[x] ?? x).join("، ")}
                </div>
              )}
              {a.fc_lo != null && a.fc_hi != null && (
                <div>
                  {fill(t.recordings.counters, { lo: f.int(a.fc_lo), hi: f.int(a.fc_hi) })}. {t.recordings.countersHint}
                </div>
              )}
              {a.alt_lo != null && a.alt_hi != null && <div>{fill(t.recordings.altitude, { lo: f.int(a.alt_lo), hi: f.int(a.alt_hi) })}</div>}
              {a.v_max > 0 && <div>{fill(t.recordings.maxSpeed, { v: f.int(a.v_max) })}</div>}
              {a.serial_rows != null && <div>{fill(t.recordings.serialRows, { n: f.int(a.serial_rows) })}</div>}
              <div className="text-dim">
                {t.recordings.folder}: <Mono copy>{e.path}</Mono>
              </div>
            </div>
          )}
        </div>
        <div className="flex shrink-0 flex-col items-stretch gap-1.5">
          <Button variant="primary" size="sm" icon={<PlayCircle className="size-3.5" />} disabled={!vd.analyzed || !vd.hil_ready} onClick={onHil}>
            {t.recordings.prepareHil}
          </Button>
          <Button size="sm" icon={<Copy className="size-3.5" />} onClick={onCopy}>
            {t.recordings.copy}
          </Button>
          {a && (
            <button className="flex items-center justify-center gap-1 text-[12px] text-muted hover:text-fg" onClick={() => setOpen(!open)} aria-expanded={open}>
              {t.recordings.details}
              <ChevronDown className={clsx("size-3.5 transition-transform", open && "rotate-180")} />
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

export default function RecordingsPage() {
  const { t, f, fill } = useI18n();
  const board = useBoard();
  const toast = useStore((s) => s.toast);
  const [roots, setRoots] = useState<RecordingRoot[] | null>(null);
  const [reading, setReading] = useState<Set<string>>(new Set());
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [hideEmpty, setHideEmpty] = useState(true);
  const [copyItems, setCopyItems] = useState<RecordingView[] | null>(null);
  const [hilItem, setHilItem] = useState<string | null>(null);
  const [sizes, setSizes] = useState<Record<string, DirSize>>({});
  const [version, setVersion] = useState(0);
  const requestAction = useStore((st) => st.requestAction);
  const queue = useRef<string[]>([]);
  const running = useRef(false);
  const key = board?.key;
  const s = board?.snapshot;
  const clockBad = (s?.report.identity?.time_unix ?? 2e9) < 1704067200 || Math.abs(s?.clock_skew_s ?? 0) > 3600;

  const pump = useCallback(async () => {
    if (!key || running.current) return;
    running.current = true;
    while (queue.current.length) {
      const path = queue.current.shift()!;
      setReading((r) => new Set(r).add(path));
      try {
        setRoots(await api.analyzeRecording(key, path));
      } catch (e) {
        toast({ kind: "error", title: asError(e).message });
      } finally {
        setReading((r) => {
          const n = new Set(r);
          n.delete(path);
          return n;
        });
      }
    }
    running.current = false;
  }, [key, toast]);

  const read = useCallback(
    (paths: string[]) => {
      for (const p of paths) if (!queue.current.includes(p)) queue.current.push(p);
      void pump();
    },
    [pump],
  );

  // what each recording holds on disk (in the background: a logger session is tens of thousands of files)
  const measure = useCallback(
    async (paths: string[]) => {
      if (!key || !paths.length) return;
      try {
        const r = await api.recordingSizes(key, paths);
        setSizes((m) => ({ ...m, ...Object.fromEntries(r.map((x) => [x.path, x])) }));
      } catch {
        /* sizes are a help, not a need: the delete plan measures again */
      }
    },
    [key],
  );

  useEffect(() => {
    if (!key) return;
    let gone = false;
    queue.current = [];
    api
      .listRecordings(key)
      .then((r) => {
        if (gone) return;
        setRoots(r);
        void measure(r.flatMap((x) => x.items).map((i) => i.entry.path));
        // the newest ones are read at once; the rest on request
        const fresh = r.flatMap((x) => x.items).filter((i) => !i.verdict.analyzed && i.verdict.quality !== "empty").slice(0, AUTO_READ);
        read(fresh.map((i) => i.entry.path));
      })
      .catch((e) => !gone && toast({ kind: "error", title: asError(e).message }));
    return () => {
      gone = true;
    };
  }, [key, read, toast, measure, version]);

  const all = useMemo(() => (roots ?? []).flatMap((r) => r.items), [roots]);
  const busy = useMemo(() => (s ? busyRecordings(s, all) : new Set<string>()), [s, all]);
  if (!board || !s) return null;
  const unread = all.filter((i) => !i.verdict.analyzed && i.verdict.quality !== "empty");
  const hidden = all.filter((i) => i.verdict.quality === "empty").length;
  const pick = (i: RecordingView) => selected.has(i.entry.path);
  const chosen = all.filter(pick);
  const hil = all.find((i) => i.entry.path === hilItem) ?? null;
  const deletable = chosen.filter((i) => !busy.has(i.entry.path));
  const chosenBytes = deletable.reduce((n, i) => n + (sizes[i.entry.path]?.bytes ?? 0), 0);
  const unmeasured = deletable.some((i) => !sizes[i.entry.path]);
  const bare = all.filter((i) => imagesOf(i) === 0 && !busy.has(i.entry.path));
  const remove = () =>
    requestAction(board.key, { kind: "delete_recordings", paths: deletable.map((i) => i.entry.path) }, (out) => {
      if (!out.ok) return;
      setSelected(new Set());
      setSizes({});
      setVersion((v) => v + 1);
      toast({ kind: "success", title: t.ux.recs.deleted });
    });
  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <div>
          <h1 className="text-[22px] font-bold leading-tight">{t.recordings.title}</h1>
          <p className="mt-1 max-w-2xl text-[13px] text-muted">{t.recordings.subtitle}</p>
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <Switch checked={hideEmpty} onChange={setHideEmpty} label={t.recordings.hideEmpty} />
          {unread.length > 0 && (
            <Button size="sm" icon={<Radar className="size-3.5" />} onClick={() => read(unread.map((i) => i.entry.path))}>
              {t.recordings.readAll} ({f.int(unread.length)})
            </Button>
          )}
          {chosen.length > 0 && (
            <Button size="sm" variant="primary" icon={<Copy className="size-3.5" />} onClick={() => setCopyItems(chosen)}>
              {t.recordings.copy} {fill(t.recordings.selected, { n: f.int(chosen.length) })}
            </Button>
          )}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2 rounded-xl border border-line bg-card px-3 py-2">
        <Button
          size="sm"
          icon={<ImageOff className="size-3.5" />}
          disabled={bare.length === 0}
          onClick={() => {
            setHideEmpty(false);
            setSelected(new Set(bare.map((i) => i.entry.path)));
          }}
        >
          {fill(t.ux.recs.selectNoImages, { n: f.int(bare.length) })}
        </Button>
        <Button size="sm" variant="ghost" disabled={all.length === 0} onClick={() => setSelected(new Set(all.filter((i) => hideEmpty ? i.verdict.quality !== "empty" : true).map((i) => i.entry.path)))}>
          {t.ux.recs.selectAll}
        </Button>
        <Button size="sm" variant="ghost" disabled={chosen.length === 0} onClick={() => setSelected(new Set())}>
          {t.ux.recs.clear}
        </Button>
        <div className="flex-1" />
        {chosen.length > 0 && (
          <span className="text-[12.5px] text-muted">
            {fill(t.ux.recs.selected, { n: f.int(chosen.length), size: `${unmeasured ? "≥ " : ""}${f.bytes(chosenBytes)}` })}
          </span>
        )}
        <Button size="sm" variant="danger" icon={<Trash2 className="size-3.5" />} disabled={deletable.length === 0} onClick={remove}>
          {fill(t.ux.recs.delete, { n: f.int(deletable.length) })}
        </Button>
      </div>
      {clockBad && (
        <div className="flex items-center gap-2 rounded-lg border border-warn/30 bg-warn-soft px-3 py-2 text-[13px] text-warn">
          <CircleAlert className="size-4 shrink-0" />
          {t.recordings.clockWarn}
        </div>
      )}
      {roots === null && (
        <div className="flex items-center gap-2 py-10 text-[13px] text-muted">
          <Loader2 className="size-4 animate-spin" />
          {t.common.loading}
        </div>
      )}
      {roots !== null && all.length === 0 && <EmptyState icon={<FolderClock className="size-9" />} title={t.recordings.empty} />}
      {(roots ?? []).map((root) => {
        const items = root.items.filter((i) => !hideEmpty || i.verdict.quality !== "empty");
        if (!items.length) return null;
        return (
          <section key={root.root} className="space-y-3">
            <div className="flex items-center gap-2 text-[12.5px] text-dim">
              <ImageIcon className="size-4" />
              <Mono>{root.root}</Mono>
              {root.empty > 0 && <span>· {fill(t.recordings.hiddenEmpty, { n: f.int(root.empty) })}</span>}
            </div>
            {items.map((v) => (
              <Card
                key={v.entry.path}
                v={v}
                reading={reading.has(v.entry.path)}
                clockBad={clockBad}
                selected={pick(v)}
                size={sizes[v.entry.path]}
                busy={busy.has(v.entry.path)}
                onSelect={(on) =>
                  setSelected((cur) => {
                    const n = new Set(cur);
                    if (on) n.add(v.entry.path);
                    else n.delete(v.entry.path);
                    return n;
                  })
                }
                onRead={() => read([v.entry.path])}
                onCopy={() => setCopyItems([v])}
                onHil={() => setHilItem(v.entry.path)}
              />
            ))}
          </section>
        );
      })}
      {hideEmpty && hidden > 0 && <div className="text-[12px] text-dim">{fill(t.recordings.hiddenEmpty, { n: f.int(hidden) })}</div>}
      {copyItems && <CopyDialog boardKey={board.key} items={copyItems} onClose={() => setCopyItems(null)} />}
      {hil && <HilDialog boardKey={board.key} item={hil} onClose={() => setHilItem(null)} />}
    </div>
  );
}
