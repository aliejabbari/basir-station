import clsx from "clsx";
import {
  ArrowLeftRight,
  Bookmark,
  CheckCircle2,
  Download,
  FileUp,
  FolderOpen,
  HardDrive,
  Layers,
  Loader2,
  Map as MapIcon,
  Mountain,
  Pentagon,
  RefreshCw,
  Route,
  Save,
  Search,
  Send,
  Settings2,
  ShieldCheck,
  Square,
  Trash2,
  TriangleAlert,
  Wrench,
  X,
  XCircle,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { CoverageMap, type DemBox, type DrawTool } from "../components/CoverageMap";
import { Badge, Button, Card, Dialog, EmptyState, Mono, PageHeader, Segmented, Td, Th } from "../components/ui";
import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { corridorRings, gsd, ringFor, zoomsOf, type Cols } from "../lib/maps";
import { colsAreaKm2, colsBBox, colsCount, coveredBy, pathKm, regionCols, selectionRegion, shapeRegion } from "../lib/region";
import { useBoard, useStore } from "../lib/store";
import type {
  AreaShape,
  Coverage,
  DemSource,
  ErrorInfo,
  FileProblem,
  Holes,
  KeyChange,
  LatLon,
  MapCopy,
  MapCopyProgress,
  MapFault,
  MapScan,
  MapSide,
  RecordingView,
  Region,
  SavedArea,
  Verification,
  ZoomCompare,
} from "../lib/types";

const RECENT_KEY = "basir.map.recent";
const AREA_KEY = "basir.map.area";
const RATE_KEY = "basir.map.rate";
/** A z18 tile is ~15 kB when nothing better is known. */
const TILE_BYTES = 15_000;
/** Copy speed to a board when none was measured yet (bytes/s). */
const DEFAULT_RATE = 8e6;

function readLocal<T>(key: string, fallback: T): T {
  try {
    const v = localStorage.getItem(key);
    return v ? (JSON.parse(v) as T) : fallback;
  } catch {
    return fallback;
  }
}

function writeLocal(key: string, v: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(v));
  } catch {
    /* per-computer convenience only */
  }
}

const recentFolders = () => readLocal<string[]>(RECENT_KEY, []);
const remember = (path: string) => writeLocal(RECENT_KEY, [path, ...recentFolders().filter((p) => p !== path)].slice(0, 5));

type Scope = "all" | "area" | "route";
const newId = () => Math.random().toString(36).slice(2, 10);

export function MapPage() {
  const i18n = useI18n();
  const { t, f, fill } = i18n;
  const board = useBoard();
  const appInfo = useStore((s) => s.appInfo);
  const boards = useStore((s) => s.boards);
  const profiles = useStore((s) => s.profiles);
  const toast = useStore((s) => s.toast);
  const requestAction = useStore((s) => s.requestAction);
  const key = board?.key ?? "";
  const me: MapSide = useMemo(() => ({ kind: "board", key }), [key]);

  const [mine, setMine] = useState<MapCopy | null>(null);
  const [other, setOther] = useState<MapCopy | null>(null);
  const [otherSide, setOtherSide] = useState<MapSide | null>(null);
  const [loading, setLoading] = useState<"mine" | "other" | null>(null);
  const [scan, setScan] = useState<MapScan | null>(null);
  const [error, setError] = useState<ErrorInfo | null>(null);
  const [toBoard, setToBoard] = useState(true);
  const [scope, setScope] = useState<Scope>(() => (readLocal<AreaShape[]>(AREA_KEY, []).length ? "area" : "all"));
  // the area: shapes drawn or imported, as their union
  const [shapes, setShapesRaw] = useState<AreaShape[]>(() => readLocal<AreaShape[]>(AREA_KEY, []));
  const [selected, setSelected] = useState<string | null>(null);
  const [tool, setTool] = useState<DrawTool>("none");
  const [widthKm, setWidthKm] = useState(2);
  const [saved, setSaved] = useState<SavedArea[]>([]);
  const [fitTo, setFitTo] = useState<{ bbox: [number, number, number, number]; key: number } | null>(null);
  // a recording's route
  const [recs, setRecs] = useState<RecordingView[] | null>(null);
  const [recPath, setRecPath] = useState<string>("");
  const [route, setRoute] = useState<Coverage | null>(null);
  const [routeBusy, setRouteBusy] = useState(false);
  const [ringKm, setRingKm] = useState(1);
  // the comparison and the copy
  const [cmp, setCmp] = useState<ZoomCompare[] | null>(null);
  const [zoom, setZoom] = useState<number | null>(null);
  const [chosen, setChosen] = useState<number[]>([]);
  const [metaOnly, setMetaOnly] = useState(false);
  const [plan, setPlan] = useState<MapFault[] | null>(null);
  const [holes, setHoles] = useState<Holes | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [copy, setCopy] = useState<MapCopyProgress | null>(null);
  const [metaBusy, setMetaBusy] = useState(false);
  const [verify, setVerify] = useState<Verification | null>(null);
  const [verifyBusy, setVerifyBusy] = useState(false);
  // a DEM copy
  const [demPick, setDemPick] = useState<DemSource | null>(null);
  const [demCopy, setDemCopy] = useState<{ id: string; path: string } | null>(null);
  const [demProgress, setDemProgress] = useState<MapCopyProgress | null>(null);
  const demId = useRef<string | null>(null);

  const setShapes = useCallback((next: AreaShape[]) => {
    setShapesRaw(next);
    writeLocal(AREA_KEY, next);
  }, []);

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
    setVerify(null);
    setCopy(null);
    void scanMine(false);
  }, [scanMine]);

  useEffect(() => {
    void api
      .areasList()
      .then(setSaved)
      .catch(() => setSaved([]));
  }, []);

  useEffect(() => {
    let live = true;
    let off: (() => void) | null = null;
    void api
      .onMapScan((p) => setScan(p))
      .then((u) => {
        if (live) off = () => void u();
        else void u();
      });
    return () => {
      live = false;
      off?.();
    };
  }, []);

  const openOther = async (side: MapSide, fresh = false, deep = false) => {
    setOtherSide(side);
    setLoading("other");
    setScan(null);
    setError(null);
    try {
      const c = await api.mapCopy(side, fresh, deep);
      setOther(c);
      if (side.kind === "local") remember(c.picked ?? c.tiles_root ?? side.path);
    } catch (e) {
      setError(asError(e));
      setOther(null);
    } finally {
      setLoading(null);
      setScan(null);
    }
  };

  const pickFolder = async () => {
    const p = await api.pickFolder(t.maps.src.pickTitle);
    if (p) void openOther({ kind: "local", path: p });
  };

  useEffect(() => {
    // one listener at a time: the page re-subscribes when the other side changes
    let live = true;
    let off: (() => void) | null = null;
    void api
      .onMapCopy((p) => {
        if (demId.current && p.id === demId.current) {
          setDemProgress(p);
          if (p.state !== "running") {
            toast({ kind: p.state === "done" ? "success" : "error", title: p.state === "done" ? t.maps.dem.copied : t.maps.copyStates[p.state], body: p.error ?? undefined });
            void scanMine(true);
          }
          return;
        }
        setCopy(p);
        if (p.state !== "running") {
          if (p.verify) setVerify(p.verify);
          if (p.rate_bps > 1e5 && p.bytes > 5e6) writeLocal(RATE_KEY, p.rate_bps);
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
  const z = zoom ?? 18;
  const region: Region | null = useMemo(() => {
    if (scope === "all") return { kind: "all" };
    if (scope === "area") return selectionRegion(shapes);
    if (!route?.track?.length) return null;
    const lats = route.track.map((p) => p[0]);
    return { kind: "route", points: route.track, ring: ringFor(ringKm, z, (Math.min(...lats) + Math.max(...lats)) / 2) };
  }, [scope, shapes, route, ringKm, z]);
  const corridor = useMemo(() => (scope === "route" && region?.kind === "route" ? corridorRings(region.points, region.ring, z) : null), [scope, region, z]);
  // the area at z18, live: tiles, km², where it lies
  const area18 = useMemo(() => (region && region.kind !== "all" ? regionCols(region, 18) : null), [region]);
  const areaStats = useMemo(() => (area18 ? { n: colsCount(area18), km2: colsAreaKm2(area18, 18), bbox: colsBBox(area18, 18) } : null), [area18]);
  const areaLat = areaStats?.bbox ? (areaStats.bbox[1] + areaStats.bbox[3]) / 2 : 33;

  const source = toBoard ? otherSide : me;
  const target = toBoard ? me : otherSide;

  useEffect(() => setVerify(null), [region, toBoard, otherSide]);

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
    if (zoom == null || !zooms.includes(zoom)) setZoom(mine?.max_zoom && zooms.includes(mine.max_zoom) ? mine.max_zoom : zooms.includes(18) ? 18 : zooms[zooms.length - 1] ?? null);
  }, [zooms, zoom, mine]);

  // the levels to copy: by default those the source has for this area inside the board's config range
  const srcLevels = useMemo(() => (cmp ?? []).filter((c) => c.source > 0).map((c) => c.z), [cmp]);
  useEffect(() => {
    if (!cmp) return;
    setChosen((cur) => {
      const keep = cur.filter((q) => srcLevels.includes(q));
      if (keep.length) return keep;
      const lo = mine?.min_zoom ?? 0;
      const hi = mine?.max_zoom ?? 23;
      const inCfg = srcLevels.filter((q) => q >= lo && q <= hi);
      return inCfg.length ? inCfg : srcLevels.length ? [srcLevels.includes(18) ? 18 : srcLevels[srcLevels.length - 1]] : [];
    });
  }, [cmp, srcLevels, mine?.min_zoom, mine?.max_zoom]);

  // the holes: tiles of the area at the shown zoom that neither side has
  useEffect(() => {
    setHoles(null);
    if (!mine || !region || region.kind === "all") return;
    let live = true;
    const timer = window.setTimeout(() => {
      api
        .mapHoles(otherSide, me, region, z)
        .then((h) => live && setHoles(h))
        .catch(() => live && setHoles(null));
    }, 250);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [mine, other, region, otherSide, me, z]);
  const holeCols: Cols | null = useMemo(() => (holes?.n ? new Map(Object.entries(holes.cols).map(([k, v]) => [Number(k), v])) : null), [holes]);

  // what the chosen levels mean for BASIR on the board
  useEffect(() => {
    setPlan(null);
    if (!otherSide || !other || !toBoard || !region || !chosen.length) return;
    let live = true;
    api
      .mapZoomPlan(otherSide, me, region, chosen, metaOnly)
      .then((p) => live && setPlan(p))
      .catch(() => live && setPlan(null));
    return () => {
      live = false;
    };
  }, [otherSide, other, toBoard, region, chosen, metaOnly, me, mine]);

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

  // ─── the area's shapes ───
  const counter = (kind: AreaShape["kind"]) => shapes.filter((s) => s.kind === kind).length + 1;
  const newShape = (kind: "polygon" | "route" | "rect", pts: LatLon[]): AreaShape => {
    const id = newId();
    if (kind === "polygon") return { kind: "polygon", id, name: fill(t.maps.area.names.polygon, { n: counter("polygon") }), rings: [pts], buffer_km: 0 };
    if (kind === "route") return { kind: "corridor", id, name: fill(t.maps.area.names.route, { n: counter("corridor") }), points: pts, km: widthKm };
    const [a, b] = pts;
    return { kind: "rect", id, name: fill(t.maps.area.names.rect, { n: counter("rect") }), bbox: [Math.min(a[1], b[1]), Math.min(a[0], b[0]), Math.max(a[1], b[1]), Math.max(a[0], b[0])] };
  };
  const showShapes = (list: AreaShape[]) => {
    const c = list.length ? regionCols(selectionRegion(list)!, 14) : null;
    const bb = c ? colsBBox(c, 14) : null;
    if (bb) setFitTo({ bbox: bb, key: Date.now() });
  };
  const chooseTool = (tl: DrawTool) => {
    if (tl !== "none") setScope("area");
    setTool(tl);
  };

  const importArea = async () => {
    const path = await api.pickAreaFile(t.maps.area.importTitle);
    if (!path) return;
    try {
      const im = await api.areaImport(path, widthKm);
      const fresh = im.shapes.map((s) => ({ ...s, id: newId() }));
      setShapes([...shapes, ...fresh]);
      setScope("area");
      showShapes([...shapes, ...fresh]);
      const notes = im.notes.map((n) => {
        const [code, v] = n.split(":");
        const s = t.maps.area.importNotes[code as keyof typeof t.maps.area.importNotes] ?? t.maps.routeNotes[code as keyof typeof t.maps.routeNotes];
        return s ? fill(s, { n: v ?? "", km: "" }) : n;
      });
      toast({
        kind: "success",
        title: fill(t.maps.area.imported, { n: f.int(fresh.length), format: t.maps.area.formats[im.format as keyof typeof t.maps.area.formats] ?? im.format }),
        body: [im.skipped ? fill(t.maps.area.importSkipped, { n: f.int(im.skipped) }) : "", ...notes].filter(Boolean).join(" ") || undefined,
      });
    } catch (e) {
      const err = asError(e);
      toast({ kind: "error", title: t.maps.area.importFailed, body: t.maps.routeFileErrors[err.message as keyof typeof t.maps.routeFileErrors] ?? err.message });
    }
  };

  const exportArea = async (format: "geojson" | "kml") => {
    if (!shapes.length) return;
    const name = shapes.length === 1 ? shapes[0].name : t.maps.area.exportName;
    const path = await api.pickSavePath(t.maps.area.exportTitle, `${name}.${format}`, [format]);
    if (!path) return;
    try {
      await api.areaExport(path, name, shapes, format);
      toast({ kind: "success", title: t.maps.area.exported, body: path });
    } catch (e) {
      toast({ kind: "error", title: t.maps.area.exportFailed, body: asError(e).message });
    }
  };

  const saveArea = async (name: string) => {
    if (!name.trim() || !shapes.length) return;
    try {
      const a = await api.areaSave({ id: "", name: name.trim(), shapes, created_unix: 0, updated_unix: 0 });
      setSaved(await api.areasList());
      toast({ kind: "success", title: fill(t.maps.area.savedAs, { name: a.name }) });
    } catch (e) {
      const err = asError(e);
      toast({ kind: "error", title: t.maps.area.saveFailed, body: t.maps.area.saveErrors[err.message as keyof typeof t.maps.area.saveErrors] ?? err.message });
    }
  };

  const loadArea = (a: SavedArea) => {
    const list = a.shapes.map((s) => ({ ...s, id: newId() }));
    setShapes(list);
    setSelected(null);
    setScope("area");
    showShapes(list);
  };

  const deleteArea = async (a: SavedArea) => {
    try {
      await api.areaDelete(a.id);
      setSaved(await api.areasList());
    } catch (e) {
      toast({ kind: "error", title: t.maps.area.saveFailed, body: asError(e).message });
    }
  };

  const exportHoles = async (format: "kml" | "csv" | "txt") => {
    if (!region || !holes?.n) return;
    const path = await api.pickSavePath(t.maps.lack.exportTitle, `${t.maps.lack.exportName}_z${z}.${format}`, [format]);
    if (!path) return;
    try {
      const n = await api.exportHoles(path, otherSide, me, region, z, format);
      toast({ kind: "success", title: fill(t.maps.lack.exported, { n: f.int(n) }), body: path });
    } catch (e) {
      const err = asError(e);
      const [code, v] = err.message.split(":");
      toast({ kind: "error", title: t.maps.area.exportFailed, body: code === "too_many" ? fill(t.maps.lack.tooMany, { n: f.int(Number(v)) }) : err.message });
    }
  };

  const checkTarget = async () => {
    if (!source || !target || !region) return;
    setVerifyBusy(true);
    try {
      setVerify(await api.mapVerify(source, target, region, chosen, metaOnly && toBoard));
    } catch (e) {
      toast({ kind: "error", title: t.maps.verifyFailed, body: asError(e).message });
    } finally {
      setVerifyBusy(false);
    }
  };

  const fixMeta = async (side: MapSide) => {
    setMetaBusy(true);
    try {
      const r = await api.fixMapMeta(side, null);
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
      await api.startMapCopy(source, target, region, chosen, false, metaOnly && toBoard);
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

  const copyDem = async (path: string) => {
    try {
      setDemProgress(null);
      const c = await api.startDemCopy(key, path);
      demId.current = c.id;
      setDemCopy(c);
    } catch (e) {
      toast({ kind: "error", title: t.maps.dem.copyFailed, body: asError(e).message });
    }
  };

  const pickDem = async () => {
    const p = await api.pickFile(t.maps.dem.pickTitle, ["tif", "tiff"]);
    if (!p) return;
    try {
      setDemPick(await api.readDemFile(p));
    } catch (e) {
      toast({ kind: "error", title: t.maps.dem.readFailed, body: asError(e).message });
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
  const row = cmp?.find((c) => c.z === z) ?? null;
  const dems: DemBox[] = [
    ...(mine?.inventory.dem ?? []).filter((d) => d.bbox).map((d) => ({ bbox: d.bbox!, side: "a" as const, name: d.name })),
    ...(other?.inventory.dem ?? []).filter((d) => d.bbox).map((d) => ({ bbox: d.bbox!, side: "b" as const, name: d.name })),
  ];
  const running = copy?.state === "running";
  const chosenRows = (cmp ?? []).filter((c) => chosen.includes(c.z));
  const toSend = chosenRows.reduce((a, c) => a + c.missing, 0);
  const toSendBytes = chosenRows.reduce((a, c) => a + c.missing_bytes, 0);
  const rate = readLocal<number>(RATE_KEY, DEFAULT_RATE);
  const srcIdx = (toBoard ? other : mine)?.inventory.index;
  const z18 = srcIdx?.zooms["18"] ?? mine?.inventory.index.zooms["18"];
  const perTile = z18?.n ? z18.bytes / z18.n : TILE_BYTES;
  const steps = {
    area: !!region && (scope !== "area" || shapes.length > 0),
    source: !!other && !other.error,
    missing: !!cmp && !!otherSide,
    copy: copy?.state === "done",
    verified: !!verify?.ok,
  };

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
      <div className="grid gap-4 lg:grid-cols-[420px_1fr]">
        <div className="space-y-3">
          <Stepper done={steps} />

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

          {/* ① the area */}
          {mine && (
            <Card title={t.maps.steps.title.area} icon={<Pentagon className="size-4" />}>
              <div className="mb-3 flex flex-wrap items-center gap-2">
                <Segmented
                  value={scope}
                  onChange={(v) => {
                    setScope(v);
                    setTool("none");
                    if (v === "route") void loadRecs();
                  }}
                  options={[
                    { value: "all", label: t.maps.scope.all },
                    { value: "area", label: t.maps.scope.area, count: shapes.length || undefined },
                    { value: "route", label: t.maps.scope.route },
                  ]}
                />
              </div>
              {scope === "all" && <p className="text-[12.5px] text-muted">{t.maps.area.allHint}</p>}
              {scope === "area" && (
                <AreaPanel
                  shapes={shapes}
                  selected={selected}
                  onSelect={(id) => {
                    setSelected(id);
                    const s = shapes.find((x) => x.id === id);
                    if (s) showShapes([s]);
                  }}
                  onShapes={setShapes}
                  tool={tool}
                  onTool={chooseTool}
                  widthKm={widthKm}
                  onWidth={setWidthKm}
                  stats={areaStats}
                  perTile={perTile}
                  rate={rate}
                  saved={saved}
                  onImport={() => void importArea()}
                  onExport={(fmt) => void exportArea(fmt)}
                  onSave={(n) => void saveArea(n)}
                  onLoad={loadArea}
                  onDelete={(a) => void deleteArea(a)}
                />
              )}
              {scope === "route" && (
                <div className="space-y-2">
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
                  {route?.track?.length ? (
                    <Button
                      size="sm"
                      icon={<Route className="size-3.5" />}
                      onClick={() => {
                        const sh: AreaShape = { kind: "corridor", id: newId(), name: route.path.split("/").pop() ?? route.path, points: route.track ?? [], km: ringKm };
                        setShapes([...shapes, sh]);
                        setScope("area");
                        setSelected(sh.id);
                      }}
                    >
                      {t.maps.area.addRecording}
                    </Button>
                  ) : null}
                </div>
              )}
            </Card>
          )}

          {/* ② the source */}
          <Card
            title={t.maps.steps.title.source}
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
                <Button className="w-full" variant="primary" icon={<FolderOpen className="size-4" />} onClick={() => void pickFolder()}>
                  {t.maps.src.pick}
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
                <p className="text-[12px] text-dim">{t.maps.src.hint}</p>
              </div>
            ) : loading === "other" || !other ? (
              <div className="space-y-1.5 text-[13px] text-muted">
                <div className="flex items-center gap-2">
                  <Loader2 className="size-4 animate-spin" />
                  {t.maps.scanning}
                </div>
                {scan && scan.total > 0 && (
                  <>
                    <div className="h-1.5 overflow-hidden rounded-full bg-raised">
                      <div className="h-full rounded-full bg-accent" style={{ width: `${Math.max(2, (100 * scan.done) / scan.total)}%` }} />
                    </div>
                    <div className="text-[12px]">{fill(t.maps.src.progress, { done: f.int(scan.done), total: f.int(scan.total) })}</div>
                  </>
                )}
              </div>
            ) : (
              <div className="space-y-2">
                {other.error ? (
                  <div className="flex items-start gap-1.5 text-[12.5px] text-warn">
                    <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />
                    {t.maps.src.errors[other.error as keyof typeof t.maps.src.errors] ?? other.error}
                  </div>
                ) : (
                  <SideSummary c={other} z={z} title={otherName(otherSide)} />
                )}
                {other.picked && other.tiles_root && <p className="text-[12px] text-ok">{fill(t.maps.src.found, { root: other.tiles_root })}</p>}
                {otherSide.kind === "local" && (
                  <div className="flex flex-wrap items-center gap-2 text-[12px] text-dim">
                    <span>{fill(other.cached ? t.maps.src.cached : t.maps.src.scanned, { s: f.num(other.scan_ms / 1000, 1) })}</span>
                    <button className="text-accent hover:underline" onClick={() => void openOther(otherSide, true, true)}>
                      {t.maps.src.deep}
                    </button>
                  </div>
                )}
              </div>
            )}
          </Card>

          {/* ③ what is missing */}
          {mine && (
            <Card title={t.maps.steps.title.missing} icon={<Search className="size-4" />}>
              {!region ? (
                <p className="text-[12.5px] text-muted">{t.maps.lack.needArea}</p>
              ) : (
                <>
                  {zooms.length > 1 && (
                    <div className="mb-2 flex items-center gap-2 text-[12px] text-muted">
                      {t.maps.lack.shownZoom}
                      <Segmented value={String(z)} onChange={(v) => setZoom(Number(v))} options={zooms.map((q) => ({ value: String(q), label: `z${q}` }))} />
                    </div>
                  )}
                  <Verdict row={row} hasOther={!!otherSide} toBoard={toBoard} scope={scope} />
                  {row && region.kind !== "all" && (
                    <MissingFacts row={row} hasOther={!!otherSide} toBoard={toBoard} sourceLabel={otherSide?.kind === "board" ? t.maps.lack.otherBoard : t.maps.lack.disk} />
                  )}
                  {cmp && cmp.length > 0 && (
                    <ZoomTable cmp={cmp} z={z} hasOther={!!otherSide} toBoard={toBoard} chosen={chosen} onChosen={setChosen} lat={areaLat} />
                  )}
                  {holes && region.kind !== "all" && (
                    <div className={clsx("mt-3 rounded-lg border p-2.5 text-[12.5px]", holes.n ? "border-crit/40 bg-crit-soft" : "border-ok/40 bg-ok-soft")}>
                      <div className={clsx("flex items-start gap-1.5", holes.n ? "text-crit" : "text-ok")}>
                        {holes.n ? <TriangleAlert className="mt-0.5 size-3.5 shrink-0" /> : <CheckCircle2 className="mt-0.5 size-3.5 shrink-0" />}
                        <span>{holes.n ? fill(otherSide ? t.maps.lack.holes : t.maps.lack.holesBoard, { n: f.int(holes.n), z: holes.z }) : fill(t.maps.lack.noHoles, { z: holes.z })}</span>
                      </div>
                      {holes.n > 0 && (
                        <div className="mt-2 flex flex-wrap items-center gap-1.5">
                          <span className="text-muted">{t.maps.lack.exportAs}</span>
                          {(["kml", "csv", "txt"] as const).map((fmt) => (
                            <Button key={fmt} size="sm" icon={<Download className="size-3.5" />} onClick={() => void exportHoles(fmt)}>
                              {t.maps.lack.formats[fmt]}
                            </Button>
                          ))}
                        </div>
                      )}
                    </div>
                  )}
                  {toBoard && region.kind !== "all" && area18 && (
                    <DemPanel
                      mine={mine}
                      other={otherSide?.kind === "local" ? other : null}
                      area={area18}
                      picked={demPick}
                      onPick={() => void pickDem()}
                      onCopy={(p) => void copyDem(p)}
                      copy={demCopy}
                      progress={demProgress}
                      onUse={(path) =>
                        mine.config_path &&
                        requestAction(key, { kind: "set_config_values", config: mine.config_path, changes: [{ key: "map.dem_path", value: path }] }, () => void scanMine(true))
                      }
                    />
                  )}
                </>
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

          {/* ④ the copy */}
          {mine && otherSide && other && (
            <Card title={t.maps.steps.title.copy} icon={<Send className="size-4" />}>
              <Segmented
                value={toBoard ? "to" : "from"}
                onChange={(v) => setToBoard(v === "to")}
                options={[
                  { value: "to", label: t.maps.toBoard },
                  { value: "from", label: t.maps.fromBoard },
                ]}
              />
              <div className="mt-3 text-[12.5px] text-muted">
                {!chosen.length
                  ? t.maps.copy.noLevels
                  : toSend > 0
                    ? fill(t.maps.copy.willSend, { n: f.int(toSend), size: f.bytes(toSendBytes), z: chosen.map((q) => `z${q}`).join("، "), time: f.duration(toSendBytes / rate) })
                    : t.maps.nothingMissing}
              </div>
              {toBoard && chosen.length > 0 && (
                <ZoomPlan
                  plan={plan}
                  chosen={chosen}
                  metaOnly={metaOnly}
                  onMetaOnly={setMetaOnly}
                  mine={mine}
                  lat={areaLat}
                  onSetConfig={(changes) => mine.config_path && requestAction(key, { kind: "set_config_values", config: mine.config_path, changes }, () => void scanMine(true))}
                />
              )}
              <Button
                variant="primary"
                className="mt-3 w-full"
                icon={<Send className="size-4" />}
                disabled={running || !region || !chosen.length || (toSend === 0 && !(metaOnly && toBoard))}
                onClick={() => setConfirm(true)}
              >
                {toBoard ? t.maps.sendToBoard : t.maps.takeFromBoard}
              </Button>
              {copy && <CopyProgress p={copy} />}
            </Card>
          )}

          {/* ⑤ verified */}
          {mine && otherSide && other && (
            <Card title={t.maps.steps.title.verified} icon={<ShieldCheck className="size-4" />}>
              <Button className="w-full" size="sm" icon={<ShieldCheck className="size-4" />} busy={verifyBusy} disabled={running || !region || !chosen.length} onClick={() => void checkTarget()}>
                {t.maps.verifyNow}
              </Button>
              {verify && !running && <VerifyResult v={verify} p={copy && copy.verify === verify ? copy : null} />}
              {verify && !running && region && region.kind !== "all" && chosenRows.length > 0 && (
                <div className="mt-2 space-y-0.5 text-[12.5px] text-muted">
                  {chosenRows.map((c) =>
                    c.wanted != null ? (
                      <div key={c.z}>
                        {fill(t.maps.recheck, {
                          z: c.z,
                          have: f.int(toBoard ? c.target : c.source),
                          want: f.int(c.wanted),
                          pct: f.num(c.wanted ? (100 * (toBoard ? c.target : c.source)) / c.wanted : 100, 1),
                        })}
                      </div>
                    ) : null,
                  )}
                </div>
              )}
              {!verify && <p className="mt-2 text-[12px] text-dim">{t.maps.verifyHint}</p>}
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
              route={scope === "route" ? route?.track ?? null : null}
              corridor={scope === "route" ? corridor : null}
              shapes={scope === "area" ? shapes : []}
              selected={selected}
              onSelect={setSelected}
              onShapes={setShapes}
              tool={tool}
              onTool={chooseTool}
              newShape={newShape}
              holes={region && region.kind !== "all" ? holeCols : null}
              fitTo={fitTo}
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
                route: t.maps.legend.route,
                corridor: t.maps.legend.corridor,
              }}
              draw={t.maps.draw}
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
          <p>{toSend > 0 ? fill(t.maps.copy.willSend, { n: f.int(toSend), size: f.bytes(toSendBytes), z: chosen.map((q) => `z${q}`).join("، "), time: f.duration(toSendBytes / rate) }) : t.maps.nothingMissing}</p>
          {region && region.kind !== "all" && areaStats && <p className="text-muted">{fill(t.maps.copy.area, { km2: f.num(areaStats.km2, 1), n: f.int(areaStats.n) })}</p>}
          <p className="text-muted">
            {t.maps.from}: <bdi className="mono">{toBoard ? otherName(otherSide) : t.maps.thisBoard}</bdi>
            <br />
            {t.maps.to}: <bdi className="mono">{toBoard ? t.maps.thisBoard : otherName(otherSide)}</bdi>
          </p>
          {metaOnly && toBoard && <p className="text-muted">{fill(t.maps.plan.metaOnlyNote, { lo: Math.min(...chosen), hi: Math.max(...chosen) })}</p>}
          <p className="text-muted">{t.maps.copyNote}</p>
          <p className="text-muted">{t.maps.copySafeNote}</p>
        </div>
      </Dialog>
    </div>
  );
}

function Stepper({ done }: { done: Record<"area" | "source" | "missing" | "copy" | "verified", boolean> }) {
  const { t } = useI18n();
  const order = ["area", "source", "missing", "copy", "verified"] as const;
  const current = order.find((s) => !done[s]);
  return (
    <ol className="flex items-center gap-1 rounded-xl border border-line bg-card px-2 py-2">
      {order.map((s, i) => (
        <li key={s} className="flex min-w-0 flex-1 items-center gap-1">
          <span
            className={clsx(
              "flex size-5 shrink-0 items-center justify-center rounded-full text-[11px] font-semibold",
              done[s] ? "bg-ok text-white" : s === current ? "bg-accent text-accent-fg" : "bg-raised text-dim",
            )}
          >
            {done[s] ? "✓" : i + 1}
          </span>
          <span className={clsx("truncate text-[11.5px]", s === current ? "font-medium text-fg" : "text-muted")}>{t.maps.steps.short[s]}</span>
        </li>
      ))}
    </ol>
  );
}

function shapeFacts(s: AreaShape, f: ReturnType<typeof useI18n>["f"], t: ReturnType<typeof useI18n>["t"], fill: ReturnType<typeof useI18n>["fill"]): string {
  const c = regionCols(shapeRegion(s), 18);
  const km2 = c ? colsAreaKm2(c, 18) : 0;
  if (s.kind === "corridor") return fill(t.maps.area.corridorFacts, { km: f.num(pathKm(s.points), 1), w: f.num(s.km, 1), km2: f.num(km2, 1) });
  if (s.kind === "polygon") return fill(s.rings.length > 1 ? t.maps.area.polygonHoles : t.maps.area.polygonFacts, { n: f.int(s.rings[0].length), h: f.int(s.rings.length - 1), km2: f.num(km2, 1) });
  return fill(t.maps.area.rectFacts, { km2: f.num(km2, 1) });
}

function AreaPanel({
  shapes,
  selected,
  onSelect,
  onShapes,
  tool,
  onTool,
  widthKm,
  onWidth,
  stats,
  perTile,
  rate,
  saved,
  onImport,
  onExport,
  onSave,
  onLoad,
  onDelete,
}: {
  shapes: AreaShape[];
  selected: string | null;
  onSelect: (id: string) => void;
  onShapes: (s: AreaShape[]) => void;
  tool: DrawTool;
  onTool: (t: DrawTool) => void;
  widthKm: number;
  onWidth: (km: number) => void;
  stats: { n: number; km2: number } | null;
  perTile: number;
  rate: number;
  saved: SavedArea[];
  onImport: () => void;
  onExport: (f: "geojson" | "kml") => void;
  onSave: (name: string) => void;
  onLoad: (a: SavedArea) => void;
  onDelete: (a: SavedArea) => void;
}) {
  const { t, f, fill } = useI18n();
  const [name, setName] = useState("");
  const facts = useMemo(() => new Map(shapes.map((s) => [s.id, shapeFacts(s, f, t, fill)])), [shapes, f, t, fill]);
  const update = (s: AreaShape) => onShapes(shapes.map((x) => (x.id === s.id ? s : x)));
  const icon = (s: AreaShape) => (s.kind === "polygon" ? <Pentagon className="size-3.5" /> : s.kind === "corridor" ? <Route className="size-3.5" /> : <Square className="size-3.5" />);
  const toolBtn = (tl: DrawTool, label: string, ic: React.ReactNode) => (
    <Button size="sm" variant={tool === tl ? "primary" : "secondary"} icon={ic} onClick={() => onTool(tool === tl ? "none" : tl)}>
      {label}
    </Button>
  );
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap gap-1.5">
        {toolBtn("polygon", t.maps.draw.polygon, <Pentagon className="size-3.5" />)}
        {toolBtn("route", t.maps.draw.route, <Route className="size-3.5" />)}
        {toolBtn("rect", t.maps.draw.rect, <Square className="size-3.5" />)}
        <Button size="sm" icon={<FileUp className="size-3.5" />} onClick={onImport}>
          {t.maps.area.import}
        </Button>
      </div>
      <label className="flex items-center gap-2 text-[12.5px] text-muted">
        {t.maps.area.newWidth}
        <input type="number" min={0.1} max={50} step={0.5} value={widthKm} onChange={(e) => onWidth(Math.max(0.1, Math.min(50, Number(e.target.value) || 2)))} className="h-7 w-20 rounded-md border border-line bg-raised px-2 text-[12.5px]" />
        {t.maps.km}
      </label>
      {tool !== "none" && <p className="rounded-lg bg-accent-soft px-2.5 py-1.5 text-[12px] text-accent">{t.maps.draw.hint[tool]}</p>}
      {!shapes.length ? (
        <p className="text-[12.5px] text-muted">{t.maps.area.empty}</p>
      ) : (
        <div className="space-y-1.5">
          {shapes.map((s) => (
            <div key={s.id} className={clsx("rounded-lg border p-2 text-[12.5px]", s.id === selected ? "border-accent bg-accent-soft/40" : "border-line")}>
              <div className="flex items-center gap-1.5">
                <button className="text-muted hover:text-fg" onClick={() => onSelect(s.id)} title={t.maps.area.show}>
                  {icon(s)}
                </button>
                <input className="h-6 min-w-0 flex-1 rounded border border-transparent bg-transparent px-1 text-[12.5px] font-medium hover:border-line focus:border-line focus:bg-raised" value={s.name} onChange={(e) => update({ ...s, name: e.target.value })} />
                <button className="text-dim hover:text-crit" title={t.maps.draw.remove} onClick={() => onShapes(shapes.filter((x) => x.id !== s.id))}>
                  <Trash2 className="size-3.5" />
                </button>
              </div>
              <div className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-[12px] text-muted">
                <span>{facts.get(s.id)}</span>
                {s.kind === "corridor" && (
                  <label className="flex items-center gap-1">
                    {t.maps.area.width}
                    <input type="number" min={0.1} max={50} step={0.5} value={s.km} onChange={(e) => update({ ...s, km: Math.max(0.1, Math.min(50, Number(e.target.value) || s.km)) })} className="h-6 w-16 rounded border border-line bg-raised px-1 text-[12px]" />
                    {t.maps.km}
                  </label>
                )}
                {s.kind === "polygon" && (
                  <label className="flex items-center gap-1">
                    {t.maps.area.buffer}
                    <input type="number" min={0} max={50} step={0.5} value={s.buffer_km} onChange={(e) => update({ ...s, buffer_km: Math.max(0, Math.min(50, Number(e.target.value) || 0)) })} className="h-6 w-16 rounded border border-line bg-raised px-1 text-[12px]" />
                    {t.maps.km}
                  </label>
                )}
              </div>
            </div>
          ))}
          {shapes.length > 1 && <p className="text-[12px] text-dim">{t.maps.area.union}</p>}
        </div>
      )}
      {stats && stats.n > 0 && (
        <div className="grid grid-cols-2 gap-2 rounded-lg border border-line p-2 text-center text-[12px]">
          <div>
            <div className="text-dim">{t.maps.area.statArea}</div>
            <div className="text-[14px] font-semibold">{fill(t.maps.area.km2, { v: f.num(stats.km2, stats.km2 < 10 ? 2 : 0) })}</div>
          </div>
          <div>
            <div className="text-dim">{t.maps.area.statTiles}</div>
            <div className="text-[14px] font-semibold">{f.int(stats.n)}</div>
          </div>
          <div>
            <div className="text-dim">{t.maps.area.statSize}</div>
            <div className="text-[14px] font-semibold">≈ {f.bytes(stats.n * perTile)}</div>
          </div>
          <div>
            <div className="text-dim">{t.maps.area.statTime}</div>
            <div className="text-[14px] font-semibold">≈ {f.duration((stats.n * perTile) / rate)}</div>
          </div>
          <div className="col-span-2 text-[11.5px] text-dim">{fill(t.maps.area.statNote, { rate: f.bytes(rate) })}</div>
        </div>
      )}
      {shapes.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          <Button size="sm" icon={<Download className="size-3.5" />} onClick={() => onExport("geojson")}>
            GeoJSON
          </Button>
          <Button size="sm" icon={<Download className="size-3.5" />} onClick={() => onExport("kml")}>
            KML
          </Button>
          <Button size="sm" variant="ghost" icon={<X className="size-3.5" />} onClick={() => onShapes([])}>
            {t.maps.area.clear}
          </Button>
        </div>
      )}
      {shapes.length > 0 && (
        <div className="flex gap-1.5">
          <input
            className="h-8 min-w-0 flex-1 rounded-lg border border-line bg-raised px-2 text-[12.5px]"
            placeholder={t.maps.area.namePlaceholder}
            value={name}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && name.trim() && (onSave(name), setName(""))}
          />
          <Button size="sm" className="h-8" icon={<Save className="size-3.5" />} disabled={!name.trim()} onClick={() => (onSave(name), setName(""))}>
            {t.maps.area.save}
          </Button>
        </div>
      )}
      {saved.length > 0 && (
        <div>
          <div className="mb-1 flex items-center gap-1.5 text-[12px] font-medium text-muted">
            <Bookmark className="size-3.5" />
            {t.maps.area.savedTitle}
          </div>
          <div className="space-y-0.5">
            {saved.map((a) => (
              <div key={a.id} className="flex items-center gap-1.5 rounded-md px-1.5 py-1 text-[12.5px] hover:bg-raised">
                <button className="min-w-0 flex-1 truncate text-start" onClick={() => onLoad(a)} title={t.maps.area.load}>
                  <bdi>{a.name}</bdi>
                  <span className="ms-1.5 text-[11.5px] text-dim">{fill(t.maps.area.shapesN, { n: f.int(a.shapes.length) })}</span>
                </button>
                <button className="text-dim hover:text-crit" title={t.maps.area.deleteSaved} onClick={() => onDelete(a)}>
                  <Trash2 className="size-3.5" />
                </button>
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

function MissingFacts({ row, hasOther, toBoard, sourceLabel }: { row: ZoomCompare; hasOther: boolean; toBoard: boolean; sourceLabel: string }) {
  const { t, f } = useI18n();
  if (row.wanted == null) return null;
  const board = hasOther ? (toBoard ? row.target : row.source) : row.source;
  const disk = hasOther ? (toBoard ? row.source : row.target) : null;
  const items: [string, number | null, string?][] = [
    [t.maps.lack.wanted, row.wanted],
    [sourceLabel, disk],
    [t.maps.lack.onBoard, board],
    [t.maps.lack.copyable, hasOther ? (toBoard ? row.missing : row.extra) : null, "text-warn"],
    [t.maps.lack.nowhere, row.nowhere, "text-crit"],
  ];
  return (
    <div className="mt-2 grid grid-cols-5 gap-1 text-center text-[11.5px]">
      {items.map(([label, v, tone]) => (
        <div key={label} className="rounded-md border border-line px-1 py-1.5">
          <div className="leading-tight text-dim">{label}</div>
          <div className={clsx("mt-0.5 text-[13px] font-semibold", v ? tone : undefined)}>{v == null ? "—" : f.int(v)}</div>
        </div>
      ))}
    </div>
  );
}

function ZoomTable({ cmp, z, hasOther, toBoard, chosen, onChosen, lat }: { cmp: ZoomCompare[]; z: number; hasOther: boolean; toBoard: boolean; chosen: number[]; onChosen: (c: number[]) => void; lat: number }) {
  const { t, f } = useI18n();
  const toggle = (q: number) => onChosen(chosen.includes(q) ? chosen.filter((x) => x !== q) : [...chosen, q].sort((a, b) => a - b));
  return (
    <div className="mt-3">
      {hasOther && <div className="mb-1 flex items-center gap-1.5 text-[12px] font-medium text-muted"><Layers className="size-3.5" />{t.maps.lack.pickLevels}</div>}
      <table className="w-full text-[12.5px]">
        <thead>
          <tr>
            {hasOther && <Th />}
            <Th>{t.maps.zoom}</Th>
            <Th>{hasOther ? (toBoard ? t.maps.source : t.maps.thisBoard) : t.maps.thisBoard}</Th>
            {hasOther && <Th>{toBoard ? t.maps.thisBoard : t.maps.target}</Th>}
            <Th>{hasOther ? t.maps.lack.toCopy : t.maps.wanted}</Th>
          </tr>
        </thead>
        <tbody>
          {cmp.map((c) => (
            <tr key={c.z} className={clsx(c.z === z && "bg-raised/60")}>
              {hasOther && (
                <Td>
                  <input type="checkbox" checked={chosen.includes(c.z)} disabled={c.source === 0 && !chosen.includes(c.z)} onChange={() => toggle(c.z)} aria-label={`z${c.z}`} />
                </Td>
              )}
              <Td>
                z{c.z} <span className="text-dim">({f.num(gsd(c.z, lat), 2)} m)</span>
              </Td>
              <Td>{f.int(c.source)}</Td>
              {hasOther && <Td>{f.int(c.target)}</Td>}
              <Td className={clsx((hasOther ? c.missing : c.nowhere ?? 0) > 0 ? "text-warn" : "text-ok")}>
                {hasOther ? `${f.int(c.missing)} · ${f.bytes(c.missing_bytes)}` : c.wanted != null ? `${f.int(c.wanted - (c.nowhere ?? 0))} / ${f.int(c.wanted)}` : "—"}
              </Td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ZoomPlan({
  plan,
  chosen,
  metaOnly,
  onMetaOnly,
  mine,
  lat,
  onSetConfig,
}: {
  plan: MapFault[] | null;
  chosen: number[];
  metaOnly: boolean;
  onMetaOnly: (v: boolean) => void;
  mine: MapCopy;
  lat: number;
  onSetConfig: (changes: KeyChange[]) => void;
}) {
  const { t, f, fill } = useI18n();
  const range = useRange();
  const lo = Math.min(...chosen);
  const hi = Math.max(...chosen);
  const d = mine.default_zoom != null && mine.default_zoom >= lo && mine.default_zoom <= hi ? mine.default_zoom : chosen.includes(18) ? 18 : hi;
  const cfgDiffers = mine.min_zoom !== lo || mine.max_zoom !== hi || mine.default_zoom !== d;
  const crit = new Set(["classical_off", "cfg_outside"]);
  return (
    <div className="mt-3 space-y-2 rounded-lg border border-line p-2.5 text-[12.5px]">
      <label className="flex items-start gap-2">
        <input type="checkbox" className="mt-0.5" checked={metaOnly} onChange={(e) => onMetaOnly(e.target.checked)} />
        <span>
          {fill(t.maps.plan.metaOnly, { lo, hi })}
          <span className="block text-[12px] text-dim">{t.maps.plan.metaOnlyHint}</span>
        </span>
      </label>
      <div className="text-[12px] text-muted">
        {chosen.map((q) => (
          <div key={q}>{fill(t.maps.plan.gsd, { z: q, gsd: f.num(gsd(q, lat), 2), lat: f.num(lat, 1) })}</div>
        ))}
        <div className="text-dim">{t.maps.plan.gsdNote}</div>
      </div>
      {plan?.map((x, i) => (
        <div key={i} className={clsx("flex items-start gap-1.5", crit.has(x.code) ? "text-crit" : "text-warn")}>
          <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />
          <span>{fill(t.maps.plan.codes[x.code as keyof typeof t.maps.plan.codes] ?? x.code, { z: range(x.z), text: range(x.text), gsd17: f.num(gsd(17, lat), 2), gsd18: f.num(gsd(18, lat), 2) })}</span>
        </div>
      ))}
      {plan && plan.length === 0 && (
        <div className="flex items-start gap-1.5 text-ok">
          <CheckCircle2 className="mt-0.5 size-3.5 shrink-0" />
          {t.maps.plan.ok}
        </div>
      )}
      {mine.min_zoom != null && <div className="text-[12px] text-dim">{fill(t.maps.plan.cfgNow, { lo: mine.min_zoom, hi: mine.max_zoom ?? "—", d: mine.default_zoom ?? "—" })}</div>}
      {cfgDiffers && mine.config_path && (
        <Button
          size="sm"
          icon={<Settings2 className="size-3.5" />}
          onClick={() =>
            onSetConfig([
              { key: "map.min_zoom", value: String(lo) },
              { key: "map.max_zoom", value: String(hi) },
              { key: "map.default_zoom", value: String(d) },
            ])
          }
        >
          {fill(t.maps.plan.setCfg, { lo, hi, d })}
        </Button>
      )}
    </div>
  );
}

function DemPanel({
  mine,
  other,
  area,
  picked,
  onPick,
  onCopy,
  copy,
  progress,
  onUse,
}: {
  mine: MapCopy;
  other: MapCopy | null;
  area: Cols;
  picked: DemSource | null;
  onPick: () => void;
  onCopy: (path: string) => void;
  copy: { id: string; path: string } | null;
  progress: MapCopyProgress | null;
  onUse: (path: string) => void;
}) {
  const { t, f, fill } = useI18n();
  const active = mine.inventory.dem.find((d) => d.path === mine.dem_path) ?? (mine.dem_path ? mine.inventory.dem.find((d) => mine.dem_path?.endsWith(`/${d.name}`)) : undefined);
  const cover = active?.bbox ? coveredBy(area, 18, active.bbox) : null;
  const good = cover != null && cover >= 0.999;
  const candidates = [...(other?.inventory.dem ?? []), ...(picked ? [picked] : [])].filter((d) => d.ok && d.bbox).map((d) => ({ d, cover: coveredBy(area, 18, d.bbox!) }));
  const running = progress?.state === "running";
  return (
    <div className="mt-3 rounded-lg border border-line p-2.5 text-[12.5px]">
      <div className="mb-1.5 flex items-center gap-1.5 font-medium">
        <Mountain className="size-3.5" />
        {t.maps.dem.title}
      </div>
      <div className={clsx("flex items-start gap-1.5", good ? "text-ok" : "text-warn")}>
        {good ? <CheckCircle2 className="mt-0.5 size-3.5 shrink-0" /> : <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />}
        <span>
          {!mine.dem_path
            ? t.maps.dem.noConfig
            : !active
              ? fill(t.maps.dem.missingFile, { path: mine.dem_path })
              : cover == null
                ? fill(t.maps.dem.noBox, { name: active.name })
                : fill(good ? t.maps.dem.covers : t.maps.dem.partly, { name: active.name, pct: f.num(100 * cover, 1) })}
        </span>
      </div>
      {!good && (
        <div className="mt-2 space-y-1.5">
          {candidates.length > 0 && <div className="text-muted">{t.maps.dem.candidates}</div>}
          {candidates.map(({ d, cover: c }) => (
            <div key={d.path} className="flex items-center justify-between gap-2 rounded-md bg-raised px-2 py-1">
              <span className="min-w-0 truncate">
                <bdi className="mono">{d.name}</bdi>
                <span className={clsx("ms-1.5", c >= 0.999 ? "text-ok" : "text-warn")}>{fill(t.maps.dem.coverPct, { pct: f.num(100 * c, 1) })}</span>
                {d.size != null && <span className="ms-1.5 text-dim">{f.bytes(d.size)}</span>}
              </span>
              <Button size="sm" disabled={running} onClick={() => onCopy(d.path)}>
                {t.maps.dem.copy}
              </Button>
            </div>
          ))}
          <Button size="sm" icon={<FolderOpen className="size-3.5" />} onClick={onPick}>
            {t.maps.dem.pick}
          </Button>
        </div>
      )}
      {progress && <CopyProgress p={progress} />}
      {progress?.state === "done" && copy && mine.config_path && mine.dem_path !== copy.path && (
        <div className="mt-2 space-y-1.5">
          <p className="text-muted">{fill(t.maps.dem.configNote, { path: copy.path })}</p>
          <Button size="sm" variant="primary" icon={<Settings2 className="size-3.5" />} onClick={() => onUse(copy.path)}>
            {t.maps.dem.useIt}
          </Button>
        </div>
      )}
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
      <div className="flex flex-wrap gap-1">
        {zoomsOf(idx).map((q) => (
          <Badge key={q} tone="neutral">
            z{q} · {f.int(idx.zooms[String(q)].n)}
          </Badge>
        ))}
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
        {fill(scope === "route" ? t.maps.routeHas : t.maps.boxHas, { pct: f.num(pct, 1), z: row.z })}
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
  const range = useRange();
  if (!faults.length) return null;
  return (
    <div className="mb-2 space-y-1.5 text-[12.5px]">
      <div className="font-medium">
        <bdi>{who}</bdi>
      </div>
      {faults.map((x, i) => (
        <div key={i} className="flex items-start gap-1.5 text-warn">
          <TriangleAlert className="mt-0.5 size-3.5 shrink-0" />
          {fill(t.maps.faults[x.code as keyof typeof t.maps.faults] ?? x.code, { z: range(x.z) })}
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

/** "17-18" as "17 to 18", "16,17" with the language's list comma. */
function useRange() {
  const { t } = useI18n();
  return (v: string | null | undefined) =>
    (v ?? "").replace(/^(\d+)-(\d+)$/, (_, a: string, b: string) => (a === b ? a : `${a} ${t.maps.plan.to} ${b}`)).replace(/,/g, t.maps.plan.sep);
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
  const range = useRange();
  const transport = p ? (p.mismatched ?? 0) + (p.rejected_target ?? 0) + (p.lost ?? 0) : 0;
  const good = v.ok && transport === 0;
  const code = (x: MapFault) => {
    const text = x.text && /^\d+$/.test(x.text) ? f.int(Number(x.text)) : range(x.text);
    return fill(t.maps.verifyCodes[x.code as keyof typeof t.maps.verifyCodes] ?? x.code, { z: range(x.z), text });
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
