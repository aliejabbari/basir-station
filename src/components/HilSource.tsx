import clsx from "clsx";
import { CheckCircle2, ClipboardList, Loader2, MinusCircle, ScanSearch, XCircle } from "lucide-react";
import { useEffect, useMemo, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { Action, HilCheck, HilSource, RecordingView, Snapshot } from "../lib/types";
import { Button, Dialog, inputCls, Mono, Segmented } from "./ui";

// Making the serial-HIL config (or pointing it at another recording): the flight config's text with the frames
// from a recording the board listed, or from two paths on the board, and the map and DEM of that area. Every path
// is checked on the board and the map's coverage measured before the plan; the plan checks them again.

const recName = (p: string | null | undefined) => (p ?? "").split("/").slice(-2).join("/");

/** Tile folders and DEM files the board listed, with the ones the two configs name. */
function choices(s: Snapshot) {
  const cards = [s.configs.hil, s.configs.flight];
  const tiles = new Set<string>();
  const dems = new Set<string>();
  for (const c of cards) {
    if (c?.tiles_root) tiles.add(c.tiles_root);
    if (c?.dem_path) dems.add(c.dem_path);
  }
  for (const t of s.report.data?.tiles ?? []) if (t.exists) tiles.add(t.root);
  for (const d of s.report.data?.dem ?? []) if (d.exists) dems.add(d.path);
  return { tiles: [...tiles], dems: [...dems] };
}

export function HilSourceDialog({ boardKey, s, onClose }: { boardKey: string; s: Snapshot; onClose: () => void }) {
  const { t, f, fill } = useI18n();
  const requestAction = useStore((st) => st.requestAction);
  const cur = s.configs.hil ?? s.configs.flight;
  const flight = s.configs.flight;
  const [mode, setMode] = useState<"recording" | "path">(s.configs.hil ? "path" : "recording");
  const [recs, setRecs] = useState<RecordingView[] | null>(null);
  const [rec, setRec] = useState<string>("");
  const [file, setFile] = useState(cur?.data_file ?? "");
  const [images, setImages] = useState(cur?.images_dir ?? "");
  const { tiles: tileOpts, dems: demOpts } = useMemo(() => choices(s), [s]);
  const [tiles, setTiles] = useState(cur?.tiles_root ?? tileOpts[0] ?? "");
  const [dem, setDem] = useState(cur?.dem_path ?? demOpts[0] ?? "");
  const [activate, setActivate] = useState(false);
  const [check, setCheck] = useState<HilCheck | null>(null);
  const [checking, setChecking] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let gone = false;
    api
      .listRecordings(boardKey)
      .then((roots) => {
        if (gone) return;
        const items = roots.flatMap((r) => r.items).filter((i) => i.entry.images > 0 && (i.entry.kind === "logger" ? (i.entry.files["timestamps.txt"] ?? 0) >= 400 : "frames_log.tsv" in i.entry.files));
        items.sort((a, b) => Number(b.recommended) - Number(a.recommended) || (b.entry.mtime ?? 0) - (a.entry.mtime ?? 0));
        setRecs(items);
        if (items[0] && !s.configs.hil) setRec(items[0].entry.path);
      })
      .catch(() => !gone && setRecs([]));
    return () => {
      gone = true;
    };
  }, [boardKey, s.configs.hil]);

  // a new choice invalidates the last check
  useEffect(() => setCheck(null), [mode, rec, file, images, tiles, dem]);

  const source: HilSource = mode === "recording" ? { recording: rec || null, tiles_root: tiles, dem_path: dem } : { data_file: file.trim(), images_dir: images.trim(), tiles_root: tiles, dem_path: dem };
  const ready = mode === "recording" ? !!rec : !!file.trim() && !!images.trim();
  const runCheck = async () => {
    setChecking(true);
    setErr(null);
    try {
      setCheck(await api.serialHilCheck(boardKey, source));
    } catch (e) {
      setErr(asError(e).message);
    } finally {
      setChecking(false);
    }
  };
  const plan = () => {
    const a: Action = { kind: "make_serial_hil", activate };
    if (mode === "recording") a.recording = rec;
    else {
      a.data_file = file.trim();
      a.images_dir = images.trim();
    }
    if (tiles) a.tiles_root = tiles;
    if (dem) a.dem_path = dem;
    requestAction(boardKey, a, (out) => {
      if (out.ok) onClose();
    });
  };
  const cov = check?.coverage;
  const pct = (a: number, b: number) => (b > 0 ? Math.round((100 * a) / b) : 0);
  const missing = check?.stats.filter((x) => !x.exists) ?? [];

  return (
    <Dialog
      open
      wide
      onClose={onClose}
      title={t.configs.makeTitle}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t.common.cancel}
          </Button>
          <Button icon={checking ? <Loader2 className="size-4 animate-spin" /> : <ScanSearch className="size-4" />} disabled={!ready || checking} onClick={() => void runCheck()}>
            {t.configs.check}
          </Button>
          <Button variant="primary" icon={<ClipboardList className="size-4" />} disabled={!ready || !tiles || !dem || missing.length > 0} onClick={plan}>
            {t.configs.plan}
          </Button>
        </>
      }
    >
      <div className="space-y-3 text-[13px]" data-section="hil-source">
        {flight && <p className="text-muted">{fill(t.configs.fromFlight, { flight: flight.name })}</p>}
        <div className="grid grid-cols-[8rem_1fr] items-center gap-x-3 gap-y-2">
          <span className="text-muted">{t.configs.source}</span>
          <Segmented
            value={mode}
            onChange={setMode}
            options={[
              { value: "recording", label: t.configs.srcRecording },
              { value: "path", label: t.configs.srcPath },
            ]}
          />
          {mode === "recording" ? (
            <>
              <span className="text-muted">{t.configs.pickRecording}</span>
              {recs == null ? (
                <span className="flex items-center gap-2 text-dim">
                  <Loader2 className="size-4 animate-spin" />
                  {t.common.loading}
                </span>
              ) : recs.length === 0 ? (
                <span className="text-dim">{t.configs.noRecordings}</span>
              ) : (
                <select className={clsx(inputCls, "mono h-8 text-[12.5px]")} dir="ltr" value={rec} onChange={(e) => setRec(e.target.value)}>
                  {recs.map((r) => (
                    <option key={r.entry.path} value={r.entry.path}>
                      {`${r.entry.name} · ${f.int(r.entry.images)} img${r.recommended ? " ★" : ""}`}
                    </option>
                  ))}
                </select>
              )}
            </>
          ) : (
            <>
              <span className="text-muted">{t.configs.dataFile}</span>
              <input className={clsx(inputCls, "mono h-8 text-[12.5px]")} dir="ltr" value={file} placeholder="/home/vns/Desktop/moj/data/…/timestamps.txt" onChange={(e) => setFile(e.target.value)} />
              <span className="text-muted">{t.configs.imagesDir}</span>
              <input className={clsx(inputCls, "mono h-8 text-[12.5px]")} dir="ltr" value={images} placeholder="/home/vns/Desktop/moj/data/…" onChange={(e) => setImages(e.target.value)} />
            </>
          )}
          <span className="text-muted">{t.configs.tiles}</span>
          <input className={clsx(inputCls, "mono h-8 text-[12.5px]")} dir="ltr" list="hil-tiles" value={tiles} onChange={(e) => setTiles(e.target.value)} />
          <span className="text-muted">{t.configs.dem}</span>
          <input className={clsx(inputCls, "mono h-8 text-[12.5px]")} dir="ltr" list="hil-dems" value={dem} onChange={(e) => setDem(e.target.value)} />
          <datalist id="hil-tiles">
            {tileOpts.map((x) => (
              <option key={x} value={x} />
            ))}
          </datalist>
          <datalist id="hil-dems">
            {demOpts.map((x) => (
              <option key={x} value={x} />
            ))}
          </datalist>
          <span />
          <label className="flex items-center gap-2 text-muted">
            <input type="checkbox" checked={activate} onChange={(e) => setActivate(e.target.checked)} />
            {t.configs.activate}
          </label>
        </div>
        {check && (
          <ul className="space-y-1 rounded-lg border border-line bg-raised/40 px-3 py-2 text-[12.5px]" data-section="hil-check">
            {check.stats.map((x) => (
              <li key={x.path} className="flex items-center gap-2">
                {x.exists ? <CheckCircle2 className="size-4 shrink-0 text-ok" /> : <XCircle className="size-4 shrink-0 text-crit" />}
                <Mono className="min-w-0 truncate">{x.path}</Mono>
                <span className={x.exists ? "text-dim" : "text-crit"}>{x.exists ? t.configs.onBoard : t.configs.notOnBoard}</span>
              </li>
            ))}
            <li className="flex items-center gap-2">
              {!cov || !cov.has_position ? (
                <>
                  <MinusCircle className="size-4 shrink-0 text-dim" />
                  <span className="text-dim">{t.configs.noTrack}</span>
                </>
              ) : (
                <>
                  {pct(cov.under, cov.points) >= 99 ? <CheckCircle2 className="size-4 shrink-0 text-ok" /> : <XCircle className={clsx("size-4 shrink-0", pct(cov.under, cov.points) >= 90 ? "text-warn" : "text-crit")} />}
                  <span>
                    {cov.dem_points > 0
                      ? fill(t.configs.cover, { map: f.int(pct(cov.under, cov.points)), dem: f.int(pct(cov.dem_valid, cov.dem_points)) })
                      : fill(t.configs.coverMap, { map: f.int(pct(cov.under, cov.points)) })}
                  </span>
                </>
              )}
            </li>
          </ul>
        )}
        {mode === "recording" && rec && <p className="text-[12px] text-dim">{recName(rec)}</p>}
        {err && <p className="text-[12.5px] text-crit">{err}</p>}
      </div>
    </Dialog>
  );
}
