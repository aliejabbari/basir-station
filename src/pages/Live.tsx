import clsx from "clsx";
import { FolderOpen, History, Loader2, Radio, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import { GroundMap } from "../components/ground/GroundMap";
import { Hud } from "../components/ground/Hud";
import { Legend, type LegendLabels } from "../components/ground/Legend";
import { ALL_LAYERS } from "../components/ground/overlay";
import { Transport } from "../components/ground/Transport";
import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { dropTrails, type Follow } from "../lib/ground";
import { useBoard, useStore } from "../lib/store";
import type { RecordingRoot, ReplayInfo } from "../lib/types";

type Mode = { kind: "live" } | { kind: "replay"; info: ReplayInfo };

function useNow(ms: number) {
  const [now, setNow] = useState(() => Date.now() / 1000);
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now() / 1000), ms);
    return () => window.clearInterval(id);
  }, [ms]);
  return now;
}

function loadFollow(): Follow {
  try {
    return { on: true, headingUp: localStorage.getItem("basir.gcs.headingUp") === "1" };
  } catch {
    return { on: true, headingUp: false };
  }
}

/**
 * Ground control: one board's BASIR as it runs (its run folder and its JSONL stream), or a finished
 * run played again, on the board's own map tiles. Map first; the instruments, the tools and the
 * legend float over it.
 */
export default function LivePage() {
  const i18n = useI18n();
  const T = i18n.t.live;
  const board = useBoard();
  const platform = useStore((s) => s.appInfo?.platform ?? "");
  const toast = useStore((s) => s.toast);
  const [mode, setMode] = useState<Mode>({ kind: "live" });
  const [follow, setFollowState] = useState<Follow>(loadFollow);
  const [picker, setPicker] = useState(false);
  const [busy, setBusy] = useState(false);
  const [runs, setRuns] = useState<RecordingRoot[] | null>(null);
  const [marks, setMarks] = useState<[number, number][]>([]);
  const boardKey = board?.snapshot ? board.key : null;

  const sourceKey = mode.kind === "replay" ? `replay:${mode.info.id}` : boardKey ?? "";
  const live = useStore((s) => (sourceKey ? s.live[sourceKey] ?? null : null));
  const now = useNow(250);
  const viewAge = live ? Math.max(0, now - live.at) : Infinity;
  const getViewAge = useCallback(() => (live ? Math.max(0, Date.now() / 1000 - live.at) : Infinity), [live]);

  const setFollow = useCallback((f: Follow) => {
    setFollowState(f);
    try {
      localStorage.setItem("basir.gcs.headingUp", f.headingUp ? "1" : "0");
    } catch {
      /* only a preference */
    }
  }, []);

  // the board's live stream while this page shows it
  useEffect(() => {
    if (mode.kind !== "live" || !boardKey) return;
    void api.startLive(boardKey).catch(() => {});
    return () => {
      void api.stopLive(boardKey).catch(() => {});
    };
  }, [boardKey, mode.kind]);

  // a replay ends with the page or when another one opens
  const replayId = mode.kind === "replay" ? mode.info.id : null;
  useEffect(() => {
    if (!replayId) return;
    return () => {
      void api.replayClose(replayId).catch(() => {});
      useStore.getState().clearLive(`replay:${replayId}`);
      dropTrails(`replay:${replayId}`);
    };
  }, [replayId]);

  // the timeline's marks come with a view that starts over
  const rv = live?.view?.ground?.replay;
  useEffect(() => {
    if (rv?.marks?.length) setMarks(rv.marks);
  }, [rv?.marks]);

  const openReplay = async (source: Parameters<typeof api.replayOpen>[0]) => {
    setPicker(false);
    setBusy(true);
    try {
      const info = await api.replayOpen(source);
      setMarks([]);
      setMode({ kind: "replay", info });
      setFollow({ ...follow, on: false });
    } catch (e) {
      toast({ kind: "error", title: T.loadFailed, body: asError(e).message });
    } finally {
      setBusy(false);
    }
  };
  const openLocal = async () => {
    const path = await api.pickFolder(T.pickFolder);
    if (path) await openReplay({ kind: "local", path });
  };
  const togglePicker = async () => {
    const next = !picker;
    setPicker(next);
    if (next && boardKey && runs == null) {
      try {
        setRuns(await api.listRecordings(boardKey));
      } catch {
        setRuns([]);
      }
    }
  };
  const control = (cmd: Parameters<typeof api.replayControl>[1]) => {
    if (mode.kind === "replay") void api.replayControl(mode.info.id, cmd).catch(() => {});
  };

  const g = live?.view?.ground ?? null;
  const run = g?.run;
  const legend = useMemo(() => {
    const show: (keyof LegendLabels)[] = ["input", "camera", "match", "sent", "vector"];
    if (run?.classical !== false) show.splice(4, 0, "classical");
    if (run?.masih) show.push("search");
    return show;
  }, [run?.classical, run?.masih]);
  const tiles = boardKey ? api.tileUrl(`${boardKey}~run`, platform) : null;
  const basemap = api.basemapUrl(platform || "linux");
  const rtl = i18n.dir === "rtl";
  const boardRuns = (runs ?? []).filter((r) => r.kind === "basir").flatMap((r) => r.items.map((it) => it.entry));
  boardRuns.sort((a, b) => (b.mtime ?? 0) - (a.mtime ?? 0) || b.name.localeCompare(a.name));

  const noSource = mode.kind === "live" && !boardKey;
  return (
    <div className="gcs-dark relative h-full w-full overflow-hidden" data-ground-page>
      <GroundMap
        sourceKey={sourceKey || "none"}
        view={g}
        viewAge={getViewAge}
        tiles={tiles}
        basemap={basemap}
        follow={follow}
        onFollow={setFollow}
        layers={ALL_LAYERS}
        hud={{ side: rtl ? "right" : "left", width: 284 }}
        labels={T.tools}
      />
      <div className="pointer-events-none absolute inset-0 z-[700]">
        {/* the instruments */}
        {!noSource && (
          <div className="absolute start-3 top-3">
            <Hud live={live?.view ?? null} viewAge={viewAge} i18n={i18n} replay={mode.kind === "replay"} />
          </div>
        )}
        {/* live or replay, and which run */}
        <div className="absolute start-1/2 top-3 -translate-x-1/2 rtl:translate-x-1/2">
          <div className="pointer-events-auto flex h-9 items-center gap-1 rounded-xl border border-white/[0.09] bg-[#0a1017]/[0.86] p-1 text-[12.5px] shadow-[0_8px_30px_rgba(0,0,0,0.3)] backdrop-blur-md" data-source-bar>
            <button
              className={clsx("flex h-7 items-center gap-1.5 rounded-lg px-2.5", mode.kind === "live" ? "bg-white/[0.12] text-fg" : "text-muted hover:text-fg", !boardKey && "opacity-50")}
              disabled={!boardKey}
              onClick={() => {
                if (mode.kind !== "live") setFollow({ ...follow, on: true });
                setMode({ kind: "live" });
              }}
              data-live-button
            >
              <Radio className={clsx("size-3.5", mode.kind === "live" && boardKey && "text-ok")} />
              {T.live}
              {board && <span className="max-w-[12ch] truncate text-dim">{board.snapshot?.report.identity?.hostname ?? ""}</span>}
            </button>
            {mode.kind === "replay" ? (
              <span className="flex h-7 items-center gap-1.5 rounded-lg bg-white/[0.12] px-2.5 text-fg" data-replay-name>
                <History className="size-3.5 text-accent" />
                <span className="max-w-[26ch] truncate font-mono text-[11.5px]" dir="ltr" title={mode.info.dir}>
                  {mode.info.name}
                </span>
                <button
                  className="ms-0.5 rounded p-0.5 text-dim hover:text-fg"
                  onClick={() => {
                    setFollow({ ...follow, on: true });
                    setMode({ kind: "live" });
                  }}
                  title={T.closeReplay}
                  aria-label={T.closeReplay}
                >
                  <X className="size-3.5" />
                </button>
              </span>
            ) : null}
            <div className="relative">
              <button className="flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-muted hover:text-fg" onClick={() => void togglePicker()} aria-expanded={picker} data-open-run>
                {busy ? <Loader2 className="size-3.5 animate-spin" /> : <FolderOpen className="size-3.5" />}
                {busy ? T.loading : T.openRun}
              </button>
              {picker && (
                <div className="absolute end-0 top-9 w-[340px] overflow-hidden rounded-xl border border-white/[0.1] bg-[#0d141c] shadow-2xl" data-run-picker>
                  <button className="flex h-10 w-full items-center gap-2 px-3 text-start text-[13px] hover:bg-white/[0.05]" onClick={() => void openLocal()}>
                    <FolderOpen className="size-4 text-muted" />
                    {T.fromComputer}
                  </button>
                  {boardKey && (
                    <div className="border-t border-white/[0.07]">
                      <div className="px-3 pb-1 pt-2 text-[11.5px] text-dim">{T.boardRuns}</div>
                      <div className="max-h-[320px] overflow-y-auto pb-1">
                        {runs == null && <div className="px-3 py-2 text-[12px] text-dim"><Loader2 className="inline size-3.5 animate-spin" /></div>}
                        {runs != null && boardRuns.length === 0 && <div className="px-3 py-2 text-[12px] text-dim">{T.noRuns}</div>}
                        {boardRuns.slice(0, 60).map((r) => (
                          <button key={r.path} className="flex w-full items-center gap-2 px-3 py-1.5 text-start hover:bg-white/[0.05]" onClick={() => void openReplay({ kind: "board", board_key: boardKey, dir: r.path })} title={r.path}>
                            <History className="size-3.5 shrink-0 text-dim" />
                            <span className="min-w-0 flex-1 truncate font-mono text-[11.5px]" dir="ltr">
                              {r.name}
                            </span>
                            <span className="shrink-0 text-[11px] text-dim">{r.mtime ? i18n.f.date(r.mtime) : ""}</span>
                          </button>
                        ))}
                      </div>
                    </div>
                  )}
                </div>
              )}
            </div>
          </div>
        </div>
        {/* no board and no replay: say what this page can do */}
        {noSource && (
          <div className="absolute inset-0 flex items-center justify-center">
            <div className="pointer-events-auto max-w-[420px] rounded-2xl border border-white/[0.09] bg-[#0a1017]/[0.9] p-6 text-center shadow-2xl backdrop-blur-md" data-no-board>
              <div className="text-[16px] font-semibold">{T.noBoardTitle}</div>
              <p className="mt-2 text-[13px] leading-6 text-muted">{T.noBoardHint}</p>
              <button className="mt-4 inline-flex h-9 items-center gap-2 rounded-lg bg-accent px-4 text-[13px] font-medium text-accent-fg hover:brightness-110" onClick={() => void openLocal()}>
                <FolderOpen className="size-4" />
                {T.fromComputer}
              </button>
            </div>
          </div>
        )}
        {!noSource && !g?.frame && (
          <div className="absolute start-1/2 top-16 -translate-x-1/2 rtl:translate-x-1/2 rounded-lg bg-[#0a1017]/[0.8] px-3 py-1.5 text-[12px] text-muted" data-waiting>
            {mode.kind === "replay" ? T.loading : g ? T.states[g.state] : T.waitingData}
          </div>
        )}
        {/* the legend, and the replay's clock */}
        {!noSource && (
          <div className="absolute bottom-3 end-3">
            <Legend labels={T.legend} show={legend} title={T.legendTitle} />
          </div>
        )}
        {mode.kind === "replay" && rv && (
          <div className="absolute bottom-3 start-1/2 -translate-x-1/2 rtl:translate-x-1/2">
            <Transport
              replay={rv}
              marks={marks}
              onPlay={(p) => control({ op: p ? "play" : "pause" })}
              onSpeed={(x) => control({ op: "speed", x })}
              onSeek={(tt) => control({ op: "seek", t: tt })}
              labels={T.transport}
            />
          </div>
        )}
      </div>
    </div>
  );
}
