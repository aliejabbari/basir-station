import clsx from "clsx";
import { Archive, ArchiveRestore, CheckCircle2, ChevronDown, FileCog, FileText, GitCommitHorizontal, Lock, Play, Plane, RefreshCw, Search, Settings2, TriangleAlert, Video } from "lucide-react";
import { useMemo, useState } from "react";

import { HilSourceDialog } from "../components/HilSource";
import { SetupCard } from "../components/Setup";
import { ConfigAdvanced, ConfigViewer, FeatureMatrix, type ViewerTab } from "../components/SoftwareParts";
import { Badge, BidiText, Button, Card, inputCls, Mono } from "../components/ui";
import { useI18n } from "../i18n";
import { shortHash } from "../lib/format";
import { useBoard, useStore } from "../lib/store";
import type { Build, ConfigCard, ConfigExtra, ConfigSummary, Snapshot } from "../lib/types";

// The software page: what runs, the board's two configs (flight and serial HIL) as two cards, and everything else
// (other builds' configs, what a clean-up set aside, the builds) behind one "Advanced" toggle. It re-renders with
// every board snapshot (every few seconds) but shows the same thing until something real changes.

function commitOf(b: Build): string | null {
  const rel = b.release && typeof b.release.commit === "string" ? (b.release.commit as string) : null;
  return b.git?.commit ?? rel ?? b.deployed_commit ?? b.commit_from_name ?? null;
}

/** What runs: the service's build (name, commit) and whether the service runs it, and its config. */
function NowCard({ s }: { s: Snapshot }) {
  const { t, fill } = useI18n();
  const a = s.active;
  const build = (s.report.builds?.builds ?? []).find((b) => !b.alias_of && b.name === a?.unit_build);
  const up = (s.report.services?.units ?? []).some((u) => u.name === "basir-hil.service" && u.active === "active");
  const other = up && a?.running_build && a.unit_build && a.running_build !== a.unit_build ? a.running_build : null;
  const mode = s.readiness.checks.find((c) => c.id === "config")?.params.mode;
  return (
    <div className="flex flex-wrap items-center gap-x-8 gap-y-2 rounded-xl border border-line bg-card px-4 py-2.5" data-section="now">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <span className="text-[12px] text-dim">{t.software.build}</span>
        <Mono className="text-[13.5px] font-semibold">{build?.name ?? a?.unit_build ?? null}</Mono>
        {build && (
          <span className="inline-flex items-center gap-1 text-[12px] text-muted">
            <GitCommitHorizontal className="size-3.5 text-dim" />
            <Mono copy>{shortHash(commitOf(build), 8)}</Mono>
          </span>
        )}
        <Badge tone={up && !other ? "ok" : "warn"}>{!up ? t.ux.sw.stopped : other ? fill(t.ux.sw.otherRuns, { build: other }) : t.ux.sw.running}</Badge>
      </div>
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <span className="text-[12px] text-dim">{t.software.config}</span>
        <Mono className="text-[13.5px] font-semibold">{a?.config_name ?? null}</Mono>
        {a?.config_label && <Badge tone="accent">{a.config_label}</Badge>}
        {(mode === "camera" || mode === "dataset") && <Badge>{t.check[`config.${mode}`]}</Badge>}
      </div>
    </div>
  );
}

type Open = { path: string; tab: ViewerTab } | null;

/** One of the board's two configs: what it is now, and what can be done with it. */
function RoleCard({
  role,
  c,
  s,
  boardKey,
  open,
  onOpen,
  onMake,
}: {
  role: "flight" | "serial_hil";
  c: ConfigCard | null;
  s: Snapshot;
  boardKey: string;
  open: Open;
  onOpen: (path: string, tab: ViewerTab) => void;
  onMake: () => void;
}) {
  const { t, f, fill } = useI18n();
  const requestAction = useStore((st) => st.requestAction);
  const flight = role === "flight";
  const Icon = flight ? Plane : Video;
  const sync = s.configs.sync;
  const isOpen = (tab: ViewerTab) => !!c && open?.path === c.path && open.tab === tab;
  return (
    <section
      className={clsx("flex min-w-0 flex-col rounded-xl border bg-card", c?.active ? "border-ok/45" : "border-line", c && open?.path === c.path && "ring-1 ring-accent/50")}
      data-role={role}
      data-config={c?.path}
    >
      <header className="flex items-center gap-2 border-b border-line/70 px-3 py-2">
        <Icon className={clsx("size-4 shrink-0", flight ? "text-accent" : "text-info")} />
        <h3 className="text-[14px] font-semibold">{flight ? t.configs.flight : t.configs.hil}</h3>
        <span className="min-w-0 truncate text-[12px] text-dim">{flight ? t.configs.flightWhat : t.configs.hilWhat}</span>
        {c?.active && (
          <Badge tone="ok" className="ms-auto">
            {t.configs.active}
          </Badge>
        )}
      </header>
      {c ? (
        <div className="flex flex-1 flex-col gap-2 px-3 py-2.5">
          <button className="flex min-w-0 items-center gap-1.5 text-start" onClick={() => onOpen(c.path, "settings")} title={t.configs.by[c.by] ?? c.by}>
            <FileCog className="size-4 shrink-0 text-dim" />
            <bdi className="mono min-w-0 truncate text-[13px] font-semibold hover:text-accent">{c.name}</bdi>
          </button>
          <div className="flex flex-wrap items-center gap-1.5">
            {c.protocol && <Badge tone={c.protocol === "poori" ? "info" : "neutral"}>{c.protocol === "poori" ? t.configs.poori : t.configs.mohajer}</Badge>}
            {c.camera ? (
              <Badge>{t.configs.camera}</Badge>
            ) : (
              <Badge title={c.data_file ?? ""}>
                {t.configs.recording} <bdi className="mono">{(c.data_file ?? "—").split("/").slice(-2).join("/")}</bdi>
              </Badge>
            )}
            {c.label ? (
              <Badge tone="accent" title={c.calibrated ? fill(t.configs.calibrated, { date: c.calibrated }) : undefined}>
                {c.label}
              </Badge>
            ) : (
              <Badge tone="warn">{t.configs.noLabel}</Badge>
            )}
            {c.missing > 0 && <Badge tone="crit">{fill(t.configs.missing, { n: f.int(c.missing) })}</Badge>}
            {!flight && sync && (
              sync.differ.length === 0 && !sync.hil_camera_on ? (
                <Badge tone="ok">
                  <CheckCircle2 className="size-3" />
                  {t.configs.inSync}
                </Badge>
              ) : (
                <Badge tone="warn" title={[t.configs.differTitle, ...sync.differ.map((d) => `${d.key}: ${d.flight ?? "—"} → ${d.hil ?? "—"}`), sync.hil_camera_on ? t.configs.hilCameraOn : ""].filter(Boolean).join("\n")}>
                  <TriangleAlert className="size-3" />
                  {sync.differ.length ? fill(t.configs.differ, { n: f.int(sync.differ.length) }) : t.configs.hilCameraOn}
                </Badge>
              )
            )}
          </div>
          {!flight && (c.tiles_root || c.dem_path) && (
            <div className="truncate text-[11.5px] text-dim" dir="ltr" title={`${c.tiles_root ?? ""}\n${c.dem_path ?? ""}`}>
              {[c.tiles_root, c.dem_path].filter(Boolean).map((p) => (p ?? "").split("/").slice(-2).join("/")).join(" · ")}
            </div>
          )}
          <div className="mt-auto flex flex-wrap items-center gap-1.5 pt-1">
            <Button size="sm" variant={isOpen("settings") ? "primary" : "secondary"} icon={<Settings2 className="size-3.5" />} onClick={() => onOpen(c.path, "settings")}>
              {t.configs.settings}
            </Button>
            <Button size="sm" variant={isOpen("text") ? "primary" : "secondary"} icon={<FileText className="size-3.5" />} onClick={() => onOpen(c.path, "text")}>
              {t.configs.text}
            </Button>
            {!flight && (
              <Button size="sm" variant="ghost" onClick={onMake}>
                {t.configs.changeSource}
              </Button>
            )}
            <span className="ms-auto flex items-center gap-1.5">
              {!flight && sync && (sync.differ.length > 0 || sync.hil_camera_on) && (
                <Button size="sm" icon={<RefreshCw className="size-3.5" />} title={t.configs.resyncTip} onClick={() => requestAction(boardKey, { kind: "make_serial_hil", activate: false })}>
                  {t.configs.resync}
                </Button>
              )}
              {!c.active && c.missing === 0 && (
                <Button size="sm" icon={<Play className="size-3.5" />} onClick={() => requestAction(boardKey, { kind: "activate", config: c.path })}>
                  {t.configs.makeActive}
                </Button>
              )}
            </span>
          </div>
        </div>
      ) : (
        <div className="flex flex-1 flex-col gap-2 px-3 py-2.5 text-[12.5px]">
          <div className="font-medium text-warn">{flight ? t.configs.noFlight : t.configs.noHil}</div>
          <div className="text-muted">{flight ? t.configs.noFlightHint : t.configs.noHilHint}</div>
          {!flight && s.configs.flight && (
            <div className="mt-auto pt-1">
              <Button size="sm" variant="primary" onClick={onMake}>
                {t.configs.make}
              </Button>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

/** A config outside the two (another build's, or one a clean-up would set aside). */
function OtherRow({ x, c, s, boardKey, open, lock, picked, onPick, onOpen }: { x: ConfigExtra | null; c: ConfigSummary | null; s: Snapshot; boardKey: string; open: boolean; lock: string | null; picked: boolean; onPick: (on: boolean) => void; onOpen: () => void }) {
  const { t, f, fill } = useI18n();
  const requestAction = useStore((st) => st.requestAction);
  const name = c?.name ?? x?.name ?? "";
  const active = !!c && s.active?.config_real === c.path;
  return (
    <li className={clsx("flex items-center gap-2 rounded-md px-2 py-0.5", open ? "bg-accent-soft" : "hover:bg-raised")} data-config={c?.path ?? x?.path}>
      <span title={lock ?? t.ux.cfgs.pick} className="flex w-4 shrink-0 justify-center">
        {lock ? <Lock className="size-3.5 text-dim" /> : <input type="checkbox" className="size-3.5 accent-[var(--c-accent)]" checked={picked} onChange={(e) => onPick(e.target.checked)} aria-label={`${t.ux.cfgs.pick}: ${name}`} />}
      </span>
      {c ? (
        <button className="flex min-w-0 flex-1 items-center gap-1.5 py-0.5 text-start" onClick={onOpen} aria-expanded={open}>
          <FileCog className={clsx("size-3.5 shrink-0", active ? "text-ok" : "text-dim")} />
          <bdi className="mono min-w-0 truncate text-[12.5px]">{name}</bdi>
          {active && <Badge tone="ok">{t.software.active}</Badge>}
          {c.label && <Badge tone="accent">{c.label}</Badge>}
          {c.missing_inputs > 0 && <Badge tone="crit">{fill(t.software.missing, { n: f.int(c.missing_inputs) })}</Badge>}
        </button>
      ) : (
        <span className="flex min-w-0 flex-1 items-center gap-1.5 py-0.5">
          <Archive className="size-3.5 shrink-0 text-dim" />
          <bdi className="mono min-w-0 truncate text-[12.5px] text-muted">{name}</bdi>
          {x && <span className="text-[11px] text-dim">{t.configs.kinds[x.kind] ?? x.kind}</span>}
        </span>
      )}
      {c && !active && c.missing_inputs === 0 && (
        <Button size="sm" variant="ghost" onClick={() => requestAction(boardKey, { kind: "activate", config: c.path })}>
          {t.software.activate}
        </Button>
      )}
    </li>
  );
}

/** A build on the board, for information only: the build is never chosen here (a config brings its own). */
function BuildRow({ b, s, picked, onPick }: { b: Build; s: Snapshot; picked: boolean; onPick: () => void }) {
  const { t, f } = useI18n();
  const running = s.active?.running_build === b.name || s.active?.unit_build === b.name;
  const bin = b.binaries[0];
  return (
    <li className={clsx("flex items-center gap-3 rounded-lg border px-3 py-1.5", running ? "border-ok/40" : "border-line")}>
      <input type="checkbox" className="size-4 accent-[var(--c-accent)]" checked={picked} onChange={onPick} aria-label={t.builds.pickTwo} title={t.builds.pickTwo} />
      <Mono className="text-[13px] font-semibold">{b.name}</Mono>
      <span className="inline-flex items-center gap-1 text-[12px] text-muted">
        <GitCommitHorizontal className="size-3.5 text-dim" />
        <Mono>{shortHash(commitOf(b), 8)}</Mono>
      </span>
      {bin && <span className="text-[12px] text-dim">{f.date(bin.mtime, false)}</span>}
      {running && <Badge tone="ok">{t.builds.runningNow}</Badge>}
    </li>
  );
}

export default function SoftwarePage() {
  const { t, f, fill } = useI18n();
  const board = useBoard();
  const requestAction = useStore((st) => st.requestAction);
  const [open, setOpen] = useState<Open>(null);
  const [adv, setAdv] = useState(false);
  const [q, setQ] = useState("");
  const [pair, setPair] = useState<string[]>([]);
  const [pick, setPick] = useState<Set<string>>(new Set());
  const [making, setMaking] = useState(false);
  const s = board?.snapshot;
  const builds = useMemo(() => (s?.report.builds?.builds ?? []).filter((b) => !b.alias_of), [s]);
  const all = useMemo(() => builds.flatMap((b) => b.configs.map((c) => ({ b: b.name, c }))), [builds]);
  // the configs a run script starts (through the Basir_HIL link too): they are never set aside
  const started = useMemo(() => {
    const every = s?.report.builds?.builds ?? [];
    const real = (p: string) => {
      for (const a of every.filter((x) => x.alias_of)) {
        const to = every.find((x) => x.name === a.alias_of);
        if (to && p.startsWith(`${a.path}/`)) return to.path + p.slice(a.path.length);
      }
      return p;
    };
    const m = new Map<string, string>();
    for (const b of every.filter((x) => !x.alias_of)) {
      const c = b.run_script?.vars.CONFIG;
      if (c) m.set(real(c), b.name);
    }
    return m;
  }, [s]);
  if (!board || !s) return null;
  const cv = s.configs;
  const roleOf = (p: string) => (cv.flight?.path === p ? "flight" : cv.hil?.path === p ? "serial_hil" : null);
  const twoPaths = new Set([cv.flight?.path, cv.hil?.path].filter((p): p is string => !!p));
  const activeReal = s.active?.config_real ?? null;
  const match = (name: string) => !q || name.toLowerCase().includes(q.toLowerCase());
  // everything else, by build: the configs, then what a clean-up sets aside that is not a config
  const otherBuilds = builds
    .map((b) => {
      const cfgs = b.configs.filter((c) => !twoPaths.has(c.path) && match(c.name));
      const junk = cv.extras.filter((x) => x.build === b.name && x.kind !== "config" && match(x.name));
      return { b, cfgs, junk };
    })
    .filter((g) => g.cfgs.length + g.junk.length > 0);
  const otherCount = otherBuilds.reduce((n, g) => n + g.cfgs.length + g.junk.length, 0);
  const selected = all.find(({ c }) => c.path === open?.path) ?? null;
  const lockOf = (c: ConfigSummary | null): string | null =>
    !c ? null : c.path === activeReal ? t.ux.cfgs.locked : started.has(c.path) ? fill(t.ux.cfgs.usedBy, { build: started.get(c.path) ?? "" }) : null;
  const picked = all.filter(({ c }) => pick.has(c.path) && !lockOf(c)).map(({ c }) => c.path);
  const setAside = () =>
    requestAction(board.key, { kind: "delete_configs", configs: picked }, (out) => {
      if (!out.ok) return;
      setPick(new Set());
      if (open && picked.includes(open.path)) setOpen(null);
    });
  const openIt = (path: string, tab: ViewerTab) => {
    setOpen((cur) => (cur?.path === path && cur.tab === tab ? null : { path, tab }));
    window.setTimeout(() => document.querySelector('[data-section="viewer"]')?.scrollIntoView({ block: "start", behavior: "smooth" }), 60);
  };
  const tidyConfigs = cv.extras.filter((x) => x.kind === "config").length;
  const togglePair = (name: string) => setPair((p) => (p.includes(name) ? p.filter((x) => x !== name) : [...p.slice(-1), name]));
  const hist = Object.entries(s.report.builds?.history ?? {}).flatMap(([, lines]) => lines).slice(-8).reverse();
  return (
    <div className="space-y-3" data-page="software">
      <h1 className="text-[22px] font-bold leading-tight">{t.software.title}</h1>
      <NowCard s={s} />

      {cv.tidy && (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-xl border border-warn/35 bg-warn-soft px-3 py-2 text-[12.5px]" data-section="tidy">
          <Archive className="size-4 shrink-0 text-warn" />
          <span className="font-semibold">{fill(t.configs.tidyTitle, { n: f.int(cv.extras.length) })}</span>
          <span className="min-w-0 flex-1 text-muted">
            <BidiText text={fill(t.configs.tidyBody, { configs: f.int(tidyConfigs) })} />
          </span>
          <Button size="sm" variant="ghost" onClick={() => setAdv(true)}>
            {t.configs.open}
          </Button>
          <Button size="sm" variant="primary" icon={<Archive className="size-3.5" />} onClick={() => requestAction(board.key, { kind: "tidy_configs", builds: [] })}>
            {t.configs.tidy}
          </Button>
        </div>
      )}

      {cv.running_other && (
        <div className="flex flex-wrap items-center gap-3 rounded-xl border border-warn/35 bg-warn-soft px-3 py-2 text-[12.5px]">
          <TriangleAlert className="size-4 shrink-0 text-warn" />
          <span className="min-w-0 flex-1">
            <BidiText text={fill(t.configs.runningOther, { name: cv.running_other.split("/").pop() ?? cv.running_other })} />
          </span>
          {cv.flight && (
            <Button size="sm" onClick={() => requestAction(board.key, { kind: "activate", config: cv.flight!.path })}>
              {t.configs.makeFlightActive}
            </Button>
          )}
        </div>
      )}
      {cv.hil?.active && cv.flight && (
        <div className="flex flex-wrap items-center gap-3 rounded-xl border border-info/35 bg-info-soft px-3 py-2 text-[12.5px]">
          <Video className="size-4 shrink-0 text-info" />
          <span className="min-w-0 flex-1">{t.configs.hilRuns}</span>
          <Button size="sm" onClick={() => requestAction(board.key, { kind: "activate", config: cv.flight!.path })}>
            {t.configs.makeFlightActive}
          </Button>
        </div>
      )}

      <div className="grid grid-cols-1 gap-3 md:grid-cols-2" data-section="configs">
        <RoleCard role="flight" c={cv.flight} s={s} boardKey={board.key} open={open} onOpen={openIt} onMake={() => setMaking(true)} />
        <RoleCard role="serial_hil" c={cv.hil} s={s} boardKey={board.key} open={open} onOpen={openIt} onMake={() => setMaking(true)} />
      </div>

      {selected && open && <ConfigViewer key={selected.c.path} s={s} boardKey={board.key} summary={selected.c} tab={open.tab} onTab={(tab) => setOpen({ path: selected.c.path, tab })} role={roleOf(selected.c.path)} />}

      <section data-section="advanced">
        <button className="flex items-center gap-1.5 text-[13px] font-medium text-muted hover:text-fg" onClick={() => setAdv(!adv)} aria-expanded={adv}>
          <ChevronDown className={clsx("size-4 transition-transform", adv && "rotate-180")} />
          {t.ux.sw.advanced}
        </button>
        {adv && (
          <div className="mt-3 space-y-3">
            <Card
              title={fill(t.configs.others, { n: f.int(otherCount) })}
              icon={<FileCog className="size-4" />}
              actions={
                <div className="flex items-center gap-2">
                  {picked.length > 0 && (
                    <Button size="sm" icon={<Archive className="size-3.5" />} onClick={setAside}>
                      {fill(t.ux.sw.delete, { n: f.int(picked.length) })}
                    </Button>
                  )}
                  <div className="relative">
                    <Search className="pointer-events-none absolute start-2.5 top-1.5 size-4 text-dim" />
                    <input className={clsx(inputCls, "h-7 w-40 ps-8 text-[12.5px]")} placeholder={t.software.searchPh} value={q} onChange={(e) => setQ(e.target.value)} />
                  </div>
                </div>
              }
            >
              {otherBuilds.length === 0 ? (
                <div className="text-[13px] text-muted">{t.common.noData}</div>
              ) : (
                <div className="space-y-3" data-section="others">
                  {otherBuilds.map(({ b, cfgs, junk }) => {
                    const extras = cv.extras.filter((x) => x.build === b.name);
                    return (
                      <div key={b.name}>
                        <div className="mb-1 flex items-center gap-2 px-2 text-[12px] text-dim">
                          <Mono className="font-semibold text-muted">{b.name}</Mono>
                          <span>{f.int(cfgs.length + junk.length)}</span>
                          {extras.length > 0 && (
                            <Button size="sm" variant="ghost" className="ms-auto" icon={<Archive className="size-3.5" />} onClick={() => requestAction(board.key, { kind: "tidy_configs", builds: [b.name] })}>
                              {t.configs.tidy}
                            </Button>
                          )}
                        </div>
                        <ul className="max-h-72 overflow-auto">
                          {cfgs.map((c) => (
                            <OtherRow
                              key={c.path}
                              x={null}
                              c={c}
                              s={s}
                              boardKey={board.key}
                              open={open?.path === c.path}
                              lock={lockOf(c)}
                              picked={pick.has(c.path)}
                              onPick={(on) =>
                                setPick((cur) => {
                                  const n = new Set(cur);
                                  if (on) n.add(c.path);
                                  else n.delete(c.path);
                                  return n;
                                })
                              }
                              onOpen={() => openIt(c.path, "settings")}
                            />
                          ))}
                          {junk.map((x) => (
                            <OtherRow key={x.path} x={x} c={null} s={s} boardKey={board.key} open={false} lock={t.ux.cfgs.trashNote} picked={false} onPick={() => {}} onOpen={() => {}} />
                          ))}
                        </ul>
                      </div>
                    );
                  })}
                </div>
              )}
            </Card>
            <Card title={t.configs.archives} icon={<ArchiveRestore className="size-4" />}>
              {cv.archives.length === 0 ? (
                <div className="text-[13px] text-muted">{t.configs.noArchives}</div>
              ) : (
                <ul className="space-y-1" data-section="archives">
                  {cv.archives.map((a) => (
                    <li key={a.path} className="flex flex-wrap items-center gap-2 rounded-md px-2 py-1 hover:bg-raised">
                      <Archive className="size-3.5 shrink-0 text-dim" />
                      <Mono className="text-[12.5px]">{a.name}</Mono>
                      <span className="text-[12px] text-dim">{a.kind === "backups" ? t.configs.backups : fill(t.configs.archiveItems, { n: f.int(a.count), c: f.int(a.configs) })}</span>
                      {a.mtime != null && <span className="text-[12px] text-dim">{f.date(a.mtime, false)}</span>}
                      {a.kind === "set_aside" && a.build && (
                        <Button size="sm" variant="ghost" className="ms-auto" icon={<ArchiveRestore className="size-3.5" />} onClick={() => requestAction(board.key, { kind: "restore_configs", archive: a.path })}>
                          {t.configs.restore}
                        </Button>
                      )}
                    </li>
                  ))}
                </ul>
              )}
            </Card>
            <SetupCard boardKey={board.key} />
            {selected && <ConfigAdvanced key={selected.c.path} s={s} boardKey={board.key} summary={selected.c} builds={builds.map((b) => b.name)} />}
            <Card title={t.ux.cfgs.buildsTitle} icon={<GitCommitHorizontal className="size-4" />}>
              {builds.length === 0 ? (
                <div className="text-[13px] text-muted">{t.common.noData}</div>
              ) : (
                <ul className="space-y-1.5">
                  {builds.map((b) => (
                    <BuildRow key={b.name} b={b} s={s} picked={pair.includes(b.name)} onPick={() => togglePair(b.name)} />
                  ))}
                </ul>
              )}
            </Card>
            {pair.length === 2 && (s.comparison ? <FeatureMatrix c={s.comparison} pair={[pair[0], pair[1]]} /> : <Card>{t.builds.noScan}</Card>)}
            {hist.length > 0 && (
              <Card title={t.builds.history}>
                <ol className="space-y-1 text-[12.5px] text-muted">
                  {hist.map((l, i) => (
                    <li key={`${i}-${l}`}>
                      <bdi className="mono">{l}</bdi>
                    </li>
                  ))}
                </ol>
              </Card>
            )}
          </div>
        )}
      </section>
      {making && <HilSourceDialog boardKey={board.key} s={s} onClose={() => setMaking(false)} />}
    </div>
  );
}
