import clsx from "clsx";
import { ArrowLeftRight, CheckCircle2, FileUp, FolderOpen, HardDrive, Loader2, Map as MapIcon, Mountain, RefreshCw, Send, ShieldCheck, TriangleAlert, Wrench, X, XCircle } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";

import { CoverageMap, type DemBox } from "../components/CoverageMap";
import { Badge, Button, Card, Dialog, EmptyState, Mono, PageHeader, Segmented, Td, Th } from "../components/ui";
import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { corridorRings, gsd, ringFor, tileMeters, zoomsOf } from "../lib/maps";
import { useBoard, useStore } from "../lib/store";
import type { Coverage, ErrorInfo, FileProblem, MapCopy, MapCopyProgress, MapFault, MapSide, RecordingView, Region, Verification, Waypoints, ZoomCompare } from "../lib/types";

const RECENT_KEY = "basir.map.recent";

function recentFolders(): string[] {
  try {
    return JSON.parse(localStorage.getItem(RECENT_KEY) ?? "[]") as string[];
  } catch {
    return [];
  }
}

function remember(path: string) {
  try {
    localStorage.setItem(RECENT_KEY, JSON.stringify([path, ...recentFolders().filter((p) => p !== path)].slice(0, 5)));
  } catch {
    /* per-computer convenience only */
  }
}

type Scope = "all" | "route" | "file" | "box";

export function MapPage() {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const board = useBoard();
  const appInfo = useStore((s) => s.appInfo);
  const boards = useStore((s) => s.boards);
  const profiles = useStore((s) => s.profiles);
  const toast = useStore((s) => s.toast);
  const key = board?.key ?? "";
  const me: MapSide = useMemo(() => ({ kind: "board", key }), [key]);

  const [mine, setMine] = useState<MapCopy | null>(null);
  const [other, setOther] = useState<MapCopy | null>(null);
  const [otherSide, setOtherSide] = useState<MapSide | null>(null);
  const [loading, setLoading] = useState<"mine" | "other" | null>(null);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [toBoard, setToBoard] = useState(true);
  const [scope, setScope] = useState<Scope>("all");
  const [box, setBox] = useState<[number, number, number, number] | null>(null);
  const [recs, setRecs] = useState<RecordingView[] | null>(null);
  const [recPath, setRecPath] = useState<string>("");
  const [route, setRoute] = useState<Coverage | null>(null);
  const [routeBusy, setRouteBusy] = useState(false);
  const [ringKm, setRingKm] = useState(1);
  const [cmp, setCmp] = useState<ZoomCompare[] | null>(null);
  const [zoom, setZoom] = useState<number | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [copy, setCopy] = useState<MapCopyProgress | null>(null);
  const [metaBusy, setMetaBusy] = useState(false);
  const [wp, setWp] = useState<Waypoints | null>(null);
  const [wpBusy, setWpBusy] = useState(false);
  const [corridorKm, setCorridorKm] = useState(5);
  const [verify, setVerify] = useState<Verification | null>(null);
  const [verifyBusy, setVerifyBusy] = useState(false);

  const scanMine = useCallback(
    async (fresh: boolean) => {
      if (!key) return;
      setLoading("mine");
      setError(null);
      try {
        setMine(await api.mapCopy(me, fresh));
      } catch (e) {
        setError(asError(e));
      } finally {
        setLoading(null);
      }
    },
    [key, me],
  );

  useEffect(() => {
    setMine(null);
    setOther(null);
    setOtherSide(null);
    setRoute(null);
    setRecs(null);
    void scanMine(false);
  }, [scanMine]);

  const openOther = async (side: MapSide, fresh = false) => {
    setOtherSide(side);
    setLoading("other");
    setError(null);
    try {
      const c = await api.mapCopy(side, fresh);
      setOther(c);
      if (side.kind === "local" && c.tiles_root) remember(c.tiles_root);
    } catch (e) {
      setError(asError(e));
      setOther(null);
    } finally {
      setLoading(null);
    }
  };

  const pickFolder = async () => {
    const p = await api.pickFolder(t.maps.pickFolder);
    if (p) void openOther({ kind: "local", path: p });
  };

  useEffect(() => {
    // one listener at a time: the page re-subscribes when the other side changes
    let live = true;
    let off: (() => void) | null = null;
    void api
      .onMapCopy((p) => {
        setCopy(p);
        if (p.state !== "running") {
          if (p.verify) setVerify(p.verify);
          void scanMine(true);
          if (otherSide) void openOther(otherSide, true);
          const clean = p.state === "done" && (p.verify?.ok ?? true) && !p.mismatched && !p.rejected_target && !p.lost;
          toast({
            kind: clean ? "success" : p.state === "cancelled" ? "info" : p.state === "done" ? "warn" : "error",
            title: t.maps.copyStates[p.state],
            body: p.error ?? (p.verify ? (clean ? fill(t.maps.verifyOk, { n: f.int(p.verified ?? 0) }) : t.maps.verifyBad) : p.meta ?? undefined),
          });
        }
      })
      .then((u) => {
        if (live) off = () => void u();
        else void u();
      });
    return () => {
      live = false;
      off?.();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scanMine, otherSide]);

  // the region an operation is about
  const region: Region | null = useMemo(() => {
    if (scope === "all") return { kind: "all" };
    if (scope === "box") return box ? { kind: "box", bbox: box } : null;
    const z = zoom ?? 18;
    if (scope === "file") {
      if (!wp?.points.length) return null;
      const lat = wp.bbox ? (wp.bbox[1] + wp.bbox[3]) / 2 : wp.points[0][0];
      return { kind: "route", points: wp.points, ring: ringFor(corridorKm, z, lat) };
    }
    if (!route?.track?.length) return null;
    const lats = route.track.map((p) => p[0]);
    return { kind: "route", points: route.track, ring: ringFor(ringKm, z, (Math.min(...lats) + Math.max(...lats)) / 2) };
  }, [scope, box, route, ringKm, wp, corridorKm, zoom]);
  const corridor = useMemo(() => (region?.kind === "route" ? corridorRings(region.points, region.ring, zoom ?? 18) : null), [region, zoom]);

  const source = toBoard ? otherSide : me;
  const target = toBoard ? me : otherSide;

  useEffect(() => setVerify(null), [region, toBoard, otherSide, zoom]);

  useEffect(() => {
    setCmp(null);
    if (!mine || !region) return;
    const src = otherSide ? source : me;
    const tgt = otherSide ? target : null;
    if (!src) return;
    let live = true;
    api
      .mapCompare(src, tgt, region)
      .then((c) => live && setCmp(c))
      .catch(() => live && setCmp(null));
    return () => {
      live = false;
    };
  }, [mine, other, region, toBoard, otherSide, me, source, target]);

  const zooms = useMemo(() => [...new Set([...zoomsOf(mine?.inventory.index), ...zoomsOf(other?.inventory.index)])].sort((a, b) => a - b), [mine, other]);
  useEffect(() => {
    if (zoom == null || !zooms.includes(zoom)) setZoom(mine?.max_zoom && zooms.includes(mine.max_zoom) ? mine.max_zoom : zooms[zooms.length - 1] ?? null);
  }, [zooms, zoom, mine]);

  // the tour shows a comparison by itself
  useEffect(() => {
    if (appInfo?.tour && appInfo.tour_map && mine && !otherSide) void openOther({ kind: "local", path: appInfo.tour_map });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [appInfo, mine]);

  const loadRecs = async () => {
    if (recs || !key) return;
    try {
      const roots = await api.listRecordings(key);
      setRecs(roots.flatMap((r) => r.items).filter((v) => v.verdict.position !== "none" || !v.verdict.analyzed));
    } catch {
      setRecs([]);
    }
  };

  const pickRoute = async (path: string) => {
    setRecPath(path);
    setRoute(null);
    if (!path) return;
    setRouteBusy(true);
    try {
      setRoute(await api.mapRoute(key, path));
    } catch (e) {
      toast({ kind: "error", title: t.maps.routeFailed, body: asError(e).message });
    } finally {
      setRouteBusy(false);
    }
  };

  const pickRouteFile = async () => {
    const path = await api.pickRouteFile(t.maps.importTitle);
    if (!path) return;
    setWpBusy(true);
    try {
      setWp(await api.readRouteFile(path));
    } catch (e) {
      const err = asError(e);
      toast({ kind: "error", title: t.maps.routeFileFailed, body: t.maps.routeFileErrors[err.message as keyof typeof t.maps.routeFileErrors] ?? err.message });
    } finally {
      setWpBusy(false);
    }
  };

  const checkTarget = async () => {
    if (!source || !target || !region) return;
    setVerifyBusy(true);
    try {
      setVerify(await api.mapVerify(source, target, region, zoom != null ? [zoom] : []));
    } catch (e) {
      toast({ kind: "error", title: t.maps.verifyFailed, body: asError(e).message });
    } finally {
      setVerifyBusy(false);
    }
  };

  const fixMeta = async (side: MapSide) => {
    setMetaBusy(true);
    try {
      const r = await api.fixMapMeta(side);
      toast({ kind: "success", title: t.maps.metaFixed, body: r });
      if (side.kind === "board" && side.key === key) await scanMine(true);
      else if (otherSide) await openOther(otherSide, true);
    } catch (e) {
      toast({ kind: "error", title: t.maps.metaFailed, body: asError(e).message });
    } finally {
      setMetaBusy(false);
    }
  };

  const start = async () => {
    if (!source || !target || !region) return;
    setConfirm(false);
    setVerify(null);
    try {
      await api.startMapCopy(source, target, region, zoom != null ? [zoom] : [], true);
    } catch (e) {
      const err = asError(e);
      const [code, need, free] = err.message.split(":");
      toast({
        kind: "error",
        title: t.maps.copyFailed,
        body: code === "no_space" ? fill(t.maps.noSpace, { need: f.bytes(Number(need)), free: f.bytes(Number(free)) }) : code === "nothing_missing" ? t.maps.nothingMissing : err.message,
      });
    }
  };

  if (!board) return null;
  const zi = (c: MapCopy | null) => (zoom != null ? c?.inventory.index.zooms[String(zoom)] ?? null : null);
  const plat = appInfo?.platform ?? "linux";
  const otherName = (s: MapSide | null) => {
    if (!s) return "";
    if (s.kind === "local") return s.path;
    const p = profiles.find((v) => v.profile.id === boards[s.key]?.profileId);
    return p?.profile.name ?? s.key;
  };
  const otherBoards = Object.values(boards).filter((b) => b.key !== key && b.state === "connected");
  const z = zoom ?? 18;
  const row = cmp?.find((c) => c.z === z) ?? null;
  const dems: DemBox[] = [
    ...(mine?.inventory.dem ?? []).filter((d) => d.bbox).map((d) => ({ bbox: d.bbox!, side: "a" as const, name: d.name })),
    ...(other?.inventory.dem ?? []).filter((d) => d.bbox).map((d) => ({ bbox: d.bbox!, side: "b" as const, name: d.name })),
  ];
  const missingDem = other && mine ? (toBoard ? other : mine).inventory.dem.filter((d) => d.ok && !(toBoard ? mine : other).inventory.dem.some((x) => x.name === d.name && x.size === d.size)) : [];
  const running = copy?.state === "running";

  return (
    <div>
      <PageHeader
        title={t.maps.title}
        subtitle={t.maps.subtitle}
        actions={
          <Button size="sm" icon={<RefreshCw className="size-3.5" />} busy={loading === "mine"} onClick={() => void scanMine(true)}>
            {t.maps.rescan}
          </Button>
        }
      />
      {error && (
        <div className="mb-3 flex items-center gap-2 rounded-lg border border-crit/40 bg-crit-soft px-3 py-2 text-[13px] text-crit">
          <XCircle className="size-4" />
          <bdi className="mono">{error.message}</bdi>
        </div>
      )}
      <div className="grid gap-4 lg:grid-cols-[400px_1fr]">
        <div className="space-y-3">
          {/* this board */}
          <Card title={t.maps.thisBoard} icon={<HardDrive className="size-4" />}>
            {!mine ? (
              <div className="flex items-center gap-2 text-[13px] text-muted">
                <Loader2 className="size-4 animate-spin" />
                {t.maps.scanning}
              </div>
            ) : mine.error ? (
              <div className="text-[13px] text-warn">{t.maps.errors[mine.error as keyof typeof t.maps.errors] ?? mine.error}</div>
            ) : (
              <SideSummary c={mine} z={z} />
            )}
          </Card>

          {/* the other copy */}
          <Card
            title={t.maps.compareWith}
            icon={<ArrowLeftRight className="size-4" />}
            actions={
              otherSide && (
                <button className="text-dim hover:text-fg" title={t.common.close} onClick={() => (setOther(null), setOtherSide(null))}>
                  <X className="size-4" />
                </button>
              )
            }
          >
            {!otherSide ? (
              <div className="space-y-2">
                <Button className="w-full" icon={<FolderOpen className="size-4" />} onClick={() => void pickFolder()}>
                  {t.maps.pickFolder}
                </Button>
                {recentFolders().map((p) => (
                  <button key={p} className="block w-full truncate rounded-md px-2 py-1 text-start text-[12px] text-muted hover:bg-raised hover:text-fg" onClick={() => void openOther({ kind: "local", path: p })}>
                    <bdi className="mono">{p}</bdi>
                  </button>
                ))}
                {otherBoards.map((b) => (
                  <Button key={b.key} className="w-full" icon={<HardDrive className="size-4" />} onClick={() => void openOther({ kind: "board", key: b.key })}>
                    {fill(t.maps.otherBoard, { name: otherName({ kind: "board", key: b.key }) })}
                  </Button>
                ))}
                <p className="text-[12px] text-dim">{t.maps.compareHint}</p>
              </div>
            ) : loading === "other" || !other ? (
              <div className="flex items-center gap-2 text-[13px] text-muted">
                <Loader2 className="size-4 animate-spin" />
                {t.maps.scanning}
              </div>
            ) : (
              <SideSummary c={other} z={z} title={otherName(otherSide)} />
            )}
          </Card>

          {/* the comparison */}
          {mine && (
            <Card title={t.maps.result} icon={<MapIcon className="size-4" />}>
              <div className="mb-3 flex flex-wrap items-center gap-2">
                <Segmented
                  value={scope}
                  onChange={(v) => {
                    setScope(v);
                    if (v === "route") void loadRecs();
                  }}
                  options={[
                    { value: "all", label: t.maps.scope.all },
                    { value: "route", label: t.maps.scope.route },
                    { value: "file", label: t.maps.scope.file },
                    { value: "box", label: t.maps.scope.box },
                  ]}
                />
                {zooms.length > 1 && (
                  <Segmented value={String(z)} onChange={(v) => setZoom(Number(v))} options={zooms.map((q) => ({ value: String(q), label: `z${q}` }))} />
                )}
              </div>
              {scope === "route" && (
                <div className="mb-3 space-y-2">
                  <select className="h-9 w-full rounded-lg border border-line bg-raised px-2 text-[13px]" value={recPath} onChange={(e) => void pickRoute(e.target.value)}>
                    <option value="">{recs ? t.maps.pickRecording : t.maps.loadingRecordings}</option>
                    {(recs ?? []).map((v) => (
                      <option key={v.entry.path} value={v.entry.path}>
                        {v.entry.name}
                        {v.verdict.flew ? ` · ${t.maps.flew}` : ""}
                      </option>
                    ))}
                  </select>
                  <label className="flex items-center gap-2 text-[12.5px] text-muted">
                    {t.maps.margin}
                    <input type="number" min={0.2} max={20} step={0.2} value={ringKm} onChange={(e) => setRingKm(Math.max(0.2, Number(e.target.value) || 1))} className="h-7 w-20 rounded-md border border-line bg-raised px-2 text-[12.5px]" />
                    {t.maps.km}
                  </label>
                  {routeBusy && (
                    <div className="flex items-center gap-2 text-[12.5px] text-muted">
                      <Loader2 className="size-3.5 animate-spin" />
                      {t.maps.readingRoute}
                    </div>
                  )}
                  {route && <RouteVerdict c={route} />}
                </div>
              )}
              {scope === "file" && (
                <RouteFilePanel
                  wp={wp}
                  busy={wpBusy}
                  onPick={() => void pickRouteFile()}
                  km={corridorKm}
                  onKm={setCorridorKm}
                  ring={region?.kind === "route" ? region.ring : null}
                  z={z}
                />
              )}
              {scope === "box" && !box && <p className="mb-3 text-[12.5px] text-muted">{t.maps.drawBox}</p>}
              {scope === "box" && box && (
                <button className="mb-3 text-[12px] text-accent hover:underline" onClick={() => setBox(null)}>
                  {t.maps.clearBox}
                </button>
              )}
              <Verdict row={row} hasOther={!!otherSide} toBoard={toBoard} scope={scope} />
              {cmp && cmp.length > 0 && (
                <table className="mt-3 w-full text-[12.5px]">
                  <thead>
                    <tr>
                      <Th>{t.maps.zoom}</Th>
                      <Th>{otherSide ? (toBoard ? t.maps.source : t.maps.thisBoard) : t.maps.thisBoard}</Th>
                      {otherSide && <Th>{toBoard ? t.maps.thisBoard : t.maps.target}</Th>}
                      <Th>{otherSide ? t.maps.missing : t.maps.wanted}</Th>
                    </tr>
                  </thead>
                  <tbody>
                    {cmp.map((c) => (
                      <tr key={c.z} className={clsx(c.z === z && "bg-raised/60")}>
                        <Td>
                          z{c.z} <span className="text-dim">({f.num(gsd(c.z, 33), 2)} m)</span>
                        </Td>
                        <Td>{f.int(c.source)}</Td>
                        {otherSide && <Td>{f.int(c.target)}</Td>}
                        <Td className={clsx((otherSide ? c.missing : c.nowhere ?? 0) > 0 ? "text-warn" : "text-ok")}>
                          {otherSide ? `${f.int(c.missing)} · ${f.bytes(c.missing_bytes)}` : c.wanted != null ? `${f.int(c.wanted - (c.nowhere ?? 0))} / ${f.int(c.wanted)}` : "—"}
                        </Td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              )}
            </Card>
          )}

          {/* problems */}
          {mine && (mine.inventory.meta_faults.length > 0 || mine.config_faults.length > 0 || (other?.inventory.meta_faults.length ?? 0) > 0) && (
            <Card title={t.maps.problems} icon={<TriangleAlert className="size-4 text-warn" />}>
              <Faults faults={[...mine.inventory.meta_faults, ...mine.config_faults]} who={t.maps.thisBoard} onFix={mine.inventory.meta_faults.length ? () => void fixMeta(me) : undefined} busy={metaBusy} />
              {other && otherSide && other.inventory.meta_faults.length > 0 && (
                <Faults faults={other.inventory.meta_faults} who={otherName(otherSide)} onFix={() => void fixMeta(otherSide)} busy={metaBusy} />
              )}
            </Card>
          )}

          {/* send */}
          {mine && otherSide && other && (
            <Card title={t.maps.copyTitle} icon={<Send className="size-4" />}>
              <Segmented
                value={toBoard ? "to" : "from"}
                onChange={(v) => setToBoard(v === "to")}
                options={[
                  { value: "to", label: t.maps.toBoard },
                  { value: "from", label: t.maps.fromBoard },
                ]}
              />
              <div className="mt-3 text-[12.5px] text-muted">
                {row && row.missing > 0
                  ? fill(t.maps.willSend, { n: f.int(row.missing), size: f.bytes(row.missing_bytes), z: row.z })
                  : t.maps.nothingMissing}
                {missingDem.length > 0 && <div className="mt-1">{fill(t.maps.willSendDem, { names: missingDem.map((d) => d.name).join("، ") })}</div>}
              </div>
              <Button
                variant="primary"
                className="mt-3 w-full"
                icon={<Send className="size-4" />}
                disabled={running || !region || ((row?.missing ?? 0) === 0 && missingDem.length === 0)}
                onClick={() => setConfirm(true)}
              >
                {toBoard ? t.maps.sendToBoard : t.maps.takeFromBoard}
              </Button>
              <Button className="mt-2 w-full" size="sm" icon={<ShieldCheck className="size-4" />} busy={verifyBusy} disabled={running || !region} onClick={() => void checkTarget()}>
                {t.maps.verifyNow}
              </Button>
              {copy && <CopyProgress p={copy} />}
              {verify && !running && <VerifyResult v={verify} p={copy && copy.verify === verify ? copy : null} />}
            </Card>
          )}
        </div>

        <div className="h-[520px] lg:sticky lg:top-0 lg:h-[calc(100vh-150px)]">
          {mine ? (
            <CoverageMap
              z={z}
              a={{ zi: zi(mine), imagery: api.imageryUrl(mine.id, plat) }}
              b={other ? { zi: zi(other), imagery: api.imageryUrl(other.id, plat) } : null}
              basemap={api.basemapUrl(plat)}
              dems={dems}
              route={scope === "route" ? route?.track ?? null : scope === "file" ? wp?.points ?? null : null}
              corridor={scope === "route" || scope === "file" ? corridor : null}
              box={scope === "box" ? box : null}
              onBox={(b) => {
                setBox(b);
                setScope("box");
              }}
              labels={{
                both: t.maps.legend.both,
                a: t.maps.legend.board,
                b: otherSide?.kind === "board" ? t.maps.legend.otherBoard : t.maps.legend.folder,
                onlyA: t.maps.legend.onlyBoard,
                imagery: t.maps.imagery,
                satellite: t.maps.satellite,
                select: t.maps.select,
                fit: t.maps.fit,
                dem: "DEM",
                route: scope === "file" ? t.maps.legend.fileRoute : t.maps.legend.route,
                corridor: t.maps.legend.corridor,
              }}
            />
          ) : (
            <EmptyState icon={<MapIcon className="size-8" />} title={t.maps.scanning} />
          )}
        </div>
      </div>

      <Dialog
        open={confirm}
        onClose={() => setConfirm(false)}
        title={toBoard ? t.maps.sendToBoard : t.maps.takeFromBoard}
        footer={
          <>
            <Button onClick={() => setConfirm(false)}>{t.common.cancel}</Button>
            <Button variant="primary" icon={<Send className="size-4" />} onClick={() => void start()}>
              {t.maps.startCopy}
            </Button>
          </>
        }
      >
        <div className="space-y-2 text-[13px]">
          <p>
            {row ? fill(t.maps.willSend, { n: f.int(row.missing), size: f.bytes(row.missing_bytes), z: row.z }) : null}
          </p>
          <p className="text-muted">
            {t.maps.from}: <bdi className="mono">{toBoard ? otherName(otherSide) : t.maps.thisBoard}</bdi>
            <br />
            {t.maps.to}: <bdi className="mono">{toBoard ? t.maps.thisBoard : otherName(otherSide)}</bdi>
          </p>
          <p className="text-muted">{t.maps.copyNote}</p>
          <p className="text-muted">{t.maps.copySafeNote}</p>
        </div>
      </Dialog>
    </div>
  );
}

function SideSummary({ c, z, title }: { c: MapCopy; z: number; title?: string }) {
  const { t, f, fill } = useI18n();
  const idx = c.inventory.index;
  const zi = idx.zooms[String(z)];
  return (
    <div className="space-y-2 text-[13px]">
      {title && (
        <div className="truncate font-medium">
          <bdi className="mono">{title}</bdi>
        </div>
      )}
      <div className="flex flex-wrap gap-x-4 gap-y-1">
        <span>{fill(t.maps.tiles, { n: f.int(idx.n), size: f.bytes(idx.bytes) })}</span>
        {zi && <span className="text-muted">{fill(t.maps.atZoom, { z, n: f.int(zi.n) })}</span>}
        {idx.free && <span className={clsx(idx.free.free < 5e9 ? "text-warn" : "text-muted")}>{fill(t.maps.free, { size: f.bytes(idx.free.free) })}</span>}
      </div>
      {c.tiles_root && <Mono className="block truncate text-[11.5px]">{c.tiles_root}</Mono>}
      <div className="flex flex-wrap items-center gap-1.5">
        <Mountain className="size-3.5 text-dim" />
        {c.inventory.dem.length === 0 ? (
          <Badge tone="warn">{t.maps.noDem}</Badge>
        ) : (
          c.inventory.dem.map((d) => (
            <Badge key={d.path} tone={d.ok ? "ok" : "crit"} title={d.path}>
              {d.name}
              {d.size != null ? ` · ${f.bytes(d.size)}` : ""}
            </Badge>
          ))
        )}
      </div>
      {c.min_zoom != null && (
        <div className="text-[12px] text-dim">{fill(t.maps.configZoom, { lo: c.min_zoom, hi: c.max_zoom ?? c.min_zoom })}</div>
      )}
    </div>
  );
}

function Verdict({ row, hasOther, toBoard, scope }: { row: ZoomCompare | null; hasOther: boolean; toBoard: boolean; scope: Scope }) {
  const { t, f, fill } = useI18n();
  if (!row) return null;
  if (!hasOther) {
    if (row.wanted == null) return null;
    const have = row.wanted - (row.nowhere ?? 0);
    const pct = row.wanted ? (100 * have) / row.wanted : 100;
    const good = pct >= 99.99;
    return (
      <div className={clsx("flex items-center gap-2 rounded-lg px-3 py-2 text-[13.5px] font-medium", good ? "bg-ok-soft text-ok" : "bg-warn-soft text-warn")}>
        {good ? <CheckCircle2 className="size-4" /> : <TriangleAlert className="size-4" />}
        {fill(scope === "route" || scope === "file" ? t.maps.routeHas : t.maps.boxHas, { pct: f.num(pct, 1), z: row.z })}
      </div>
    );
  }
  const base = toBoard ? row.source : row.target;
  const pct = base ? (100 * row.both) / base : 100;
  const good = row.missing === 0;
  return (
    <div className={clsx("flex items-center gap-2 rounded-lg px-3 py-2 text-[13.5px] font-medium", good ? "bg-ok-soft text-ok" : "bg-warn-soft text-warn")}>
      {good ? <CheckCircle2 className="size-4" /> : <TriangleAlert className="size-4" />}
      {good
        ? fill(toBoard ? t.maps.boardHasAll : t.maps.targetHasAll, { z: row.z })
        : fill(toBoard ? t.maps.boardMisses : t.maps.targetMisses, { pct: f.num(pct, 1), n: f.int(row.missing), size: f.bytes(row.missing_bytes), z: row.z })}
    </div>
  );
}

function RouteVerdict({ c }: { c: Coverage }) {
  const { t, f, fill } = useI18n();
  if (!c.has_position) return <div className="text-[12.5px] text-warn">{t.maps.noPosition}</div>;
  const under = c.points ? (100 * c.under) / c.points : 0;
  const ring = c.ring_samples ? (100 * c.ring_complete) / c.ring_samples : 0;
  const dem = c.dem_points ? (100 * c.dem_valid) / c.dem_points : 0;
  const tone = (p: number) => (p >= 99.9 ? "text-ok" : p >= 90 ? "text-warn" : "text-crit");
  return (
    <div className="grid grid-cols-3 gap-2 rounded-lg border border-line p-2 text-center text-[12px]">
      <div>
        <div className="text-dim">{t.maps.routeUnder}</div>
        <div className={clsx("text-[15px] font-semibold", tone(under))}>{f.pct(under, 1)}</div>
      </div>
      <div>
        <div className="text-dim">{fill(t.maps.routeRing, { n: 9 })}</div>
        <div className={clsx("text-[15px] font-semibold", tone(ring))}>{f.pct(ring, 1)}</div>
      </div>
      <div>
        <div className="text-dim">DEM</div>
        <div className={clsx("text-[15px] font-semibold", tone(dem))}>{c.dem_points ? f.pct(dem, 1) : "—"}</div>
      </div>
    </div>
  );
}

function Faults({ faults, who, onFix, busy }: { faults: MapFault[]; who: string; onFix?: () => void; busy: boolean }) {
  const { t, fill } = useI18n();
  if (!faults.length) return null;
  return (
    <div className="mb-2 space-y-1.5 text-[12.5px]">
      <div className="font-medium">
        <bdi>{who}</bdi>
      </div>
      {faults.map((x, i) => (
        <div key={i} className="flex items-start gap-1.5 text-warn">
          <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />
          {fill(t.maps.faults[x.code as keyof typeof t.maps.faults] ?? x.code, { z: x.z ?? "" })}
        </div>
      ))}
      {onFix && (
        <Button size="sm" icon={<Wrench className="size-3.5" />} busy={busy} onClick={onFix}>
          {t.maps.fixMeta}
        </Button>
      )}
    </div>
  );
}

function RouteFilePanel({ wp, busy, onPick, km, onKm, ring, z }: { wp: Waypoints | null; busy: boolean; onPick: () => void; km: number; onKm: (km: number) => void; ring: number | null; z: number }) {
  const { t, f, fill } = useI18n();
  const lat = wp?.bbox ? (wp.bbox[1] + wp.bbox[3]) / 2 : 33;
  const note = (n: string) => {
    const [code, v] = n.split(":");
    const s = t.maps.routeNotes[code as keyof typeof t.maps.routeNotes];
    return s ? fill(s, { n: v ?? "", km: f.num(wp?.longest_leg_km ?? 0, 0) }) : n;
  };
  return (
    <div className="mb-3 space-y-2">
      <Button className="w-full" icon={<FileUp className="size-4" />} busy={busy} onClick={onPick}>
        {t.maps.importRoute}
      </Button>
      {!wp && <p className="text-[12px] text-dim">{t.maps.importHint}</p>}
      {wp && (
        <div className="space-y-1 rounded-lg border border-line p-2 text-[12.5px]">
          <div className="truncate font-medium">
            <bdi className="mono">{wp.name}</bdi>
          </div>
          <div className="text-muted">{fill(t.maps.routeFile, { n: f.int(wp.points.length), km: f.num(wp.length_km, 1), format: t.maps.routeFormats[wp.format as keyof typeof t.maps.routeFormats] ?? wp.format })}</div>
          {wp.skipped > 0 && <div className="text-dim">{fill(t.maps.routeSkipped, { n: f.int(wp.skipped) })}</div>}
          {wp.notes.map((n) => (
            <div key={n} className={clsx(n.startsWith("long_leg") ? "text-warn" : "text-dim")}>
              {note(n)}
            </div>
          ))}
        </div>
      )}
      <label className="flex items-center gap-2 text-[12.5px] text-muted">
        {t.maps.corridor}
        <input type="number" min={0.2} max={50} step={0.5} value={km} onChange={(e) => onKm(Math.max(0.2, Math.min(50, Number(e.target.value) || 5)))} className="h-7 w-20 rounded-md border border-line bg-raised px-2 text-[12.5px]" />
        {t.maps.km}
      </label>
      {ring != null && <p className="text-[12px] text-dim">{fill(t.maps.corridorTiles, { ring: f.int(ring), z, m: f.int(ring * tileMeters(z, lat)) })}</p>}
    </div>
  );
}

/** A reason code from either end of a copy, in words. */
function useReason() {
  const { t, fill } = useI18n();
  return (reason: string) => {
    const i = reason.indexOf(":");
    const [code, v] = i > 0 ? [reason.slice(0, i), reason.slice(i + 1)] : [reason, ""];
    const s = t.maps.reasons[code as keyof typeof t.maps.reasons];
    return s ? fill(s, { v }) : reason;
  };
}

function VerifyResult({ v, p }: { v: Verification; p: MapCopyProgress | null }) {
  const { t, f, fill } = useI18n();
  const reason = useReason();
  const transport = p ? (p.mismatched ?? 0) + (p.rejected_target ?? 0) + (p.lost ?? 0) : 0;
  const good = v.ok && transport === 0;
  const code = (x: MapFault) => {
    const text = x.text && /^\d+$/.test(x.text) ? f.int(Number(x.text)) : x.text ?? "";
    return fill(t.maps.verifyCodes[x.code as keyof typeof t.maps.verifyCodes] ?? x.code, { z: x.z ?? "", text });
  };
  const shown: FileProblem[] = p?.problems ?? [];
  return (
    <div className={clsx("mt-3 rounded-lg border p-2.5 text-[12.5px]", good ? "border-ok/40 bg-ok-soft" : "border-crit/40 bg-crit-soft")}>
      <div className={clsx("flex items-start gap-2 font-medium", good ? "text-ok" : "text-crit")}>
        {good ? <CheckCircle2 className="mt-0.5 size-4 shrink-0" /> : <XCircle className="mt-0.5 size-4 shrink-0" />}
        <span>{good ? fill(p ? t.maps.verifyOk : t.maps.verifyOkNoCopy, { n: f.int(p ? p.verified ?? 0 : v.present) }) : t.maps.verifyBad}</span>
      </div>
      {!good && (
        <ul className="mt-1.5 list-disc space-y-0.5 ps-5 text-crit">
          {v.problems.map((x, i) => (
            <li key={i}>{code(x)}</li>
          ))}
          {p && (p.mismatched ?? 0) > 0 && <li>{fill(t.maps.transport.mismatched, { n: f.int(p.mismatched ?? 0) })}</li>}
          {p && (p.rejected_target ?? 0) > 0 && <li>{fill(t.maps.transport.rejected_target, { n: f.int(p.rejected_target ?? 0) })}</li>}
          {p && (p.lost ?? 0) > 0 && <li>{fill(t.maps.transport.lost, { n: f.int(p.lost ?? 0) })}</li>}
        </ul>
      )}
      {v.warnings.length > 0 && (
        <ul className="mt-1.5 space-y-0.5 text-warn">
          {v.warnings.map((x, i) => (
            <li key={i} className="flex items-start gap-1.5">
              <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />
              {code(x)}
            </li>
          ))}
        </ul>
      )}
      <div className="mt-1.5 text-muted">
        {fill(t.maps.verifyFacts, { present: f.int(v.present), wanted: f.int(v.wanted), lo: v.meta_minzoom ?? "—", hi: v.meta_maxzoom ?? "—", ts: v.meta_tilesize ?? "—" })}
        {v.basir_zoom && <> {fill(t.maps.verifyZoom, { lo: v.basir_zoom[0], hi: v.basir_zoom[1], d: v.basir_default ?? "—" })}</>}
      </div>
      {p && (
        <div className="mt-1.5 grid grid-cols-2 gap-x-3 gap-y-0.5 text-[12px] text-muted">
          {(["sent", "verified", "kept", "rejected_source", "rejected_target", "mismatched", "lost"] as const).map((k) => (
            <div key={k} className="flex justify-between gap-2">
              <span>{t.maps.counts[k]}</span>
              <span className={clsx("mono", k !== "sent" && k !== "verified" && k !== "kept" && (p[k] ?? 0) > 0 && "text-crit")}>{f.int(p[k] ?? 0)}</span>
            </div>
          ))}
        </div>
      )}
      {shown.length > 0 && (
        <details className="mt-1.5">
          <summary className="cursor-pointer text-muted">{fill(t.maps.problemFiles, { n: f.int(shown.length) })}</summary>
          <div className="mt-1 max-h-40 space-y-0.5 overflow-auto text-[11.5px]">
            {shown.map((x) => (
              <div key={x.side + x.rel} className="flex justify-between gap-2">
                <bdi className="mono truncate">{x.rel}</bdi>
                <span className="shrink-0 text-dim">
                  {t.maps.side[x.side]} · {reason(x.reason)}
                </span>
              </div>
            ))}
          </div>
        </details>
      )}
    </div>
  );
}

function CopyProgress({ p }: { p: MapCopyProgress }) {
  const { t, f, fill } = useI18n();
  const pct = p.bytes_total > 0 ? Math.min(100, (100 * p.bytes) / p.bytes_total) : 0;
  return (
    <div className="mt-3 rounded-lg border border-line p-2.5 text-[12px]">
      <div className="flex items-center justify-between gap-2">
        <span className={clsx(p.state === "failed" ? "text-crit" : p.state === "done" ? "text-ok" : "text-fg")}>
          {p.state === "running" && p.phase && p.phase !== "copy" ? t.maps.phases[p.phase as keyof typeof t.maps.phases] ?? t.maps.copyStates[p.state] : t.maps.copyStates[p.state]}
        </span>
        {p.state === "running" && (
          <button className="text-dim hover:text-fg" onClick={() => void api.cancelMapCopy(p.id)} title={t.common.cancel}>
            <X className="size-4" />
          </button>
        )}
      </div>
      <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-raised">
        <div className={clsx("h-full rounded-full", p.state === "failed" ? "bg-crit" : p.state === "done" ? "bg-ok" : "bg-accent")} style={{ width: `${p.state === "done" ? 100 : Math.max(2, pct)}%` }} />
      </div>
      <div className="mt-1 text-muted">
        {fill(t.maps.progress, { done: f.int(p.files_done), total: f.int(p.files_total), size: f.bytes(p.bytes) })}
        {(p.verified ?? 0) > 0 && ` · ${fill(t.maps.progressVerified, { n: f.int(p.verified ?? 0) })}`}
        {(p.rejected_source ?? 0) > 0 && ` · ${fill(t.maps.progressRefused, { n: f.int(p.rejected_source ?? 0) })}`}
        {p.rate_bps > 0 && ` · ${f.bytes(p.rate_bps)}/s`}
        {p.eta_s != null && ` · ${f.duration(p.eta_s)}`}
      </div>
      {p.meta && <div className="mt-1 text-dim"><bdi className="mono">{p.meta}</bdi></div>}
      {p.error && <div className="mt-1 text-crit"><bdi className="mono">{p.error}</bdi></div>}
    </div>
  );
}

export default MapPage;
