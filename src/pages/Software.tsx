import clsx from "clsx";
import { ChevronDown, FileCog, GitCommitHorizontal, History, Lock, Play, Search, Server, Tag, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";

import { SetupCard } from "../components/Setup";
import { ConfigViewer, FeatureMatrix } from "../components/SoftwareParts";
import { Badge, Button, Card, inputCls, Mono } from "../components/ui";
import { useI18n } from "../i18n";
import { shortHash } from "../lib/format";
import { useBoard, useStore } from "../lib/store";
import type { Build, ConfigSummary, Snapshot } from "../lib/types";

function commitOf(b: Build): string | null {
  const rel = b.release && typeof b.release.commit === "string" ? (b.release.commit as string) : null;
  return b.git?.commit ?? rel ?? b.deployed_commit ?? b.commit_from_name ?? null;
}

function opencvOf(b: Build): string | null {
  const lib = b.binaries[0]?.libs.find((l) => l.startsWith("libopencv_core.so."));
  if (!lib) return null;
  const v = lib.replace("libopencv_core.so.", "");
  return /^\d{3}$/.test(v) ? `${v[0]}.${Number(v.slice(1))}` : v;
}

type Group = "flight" | "hil" | "other";

function groupOf(c: ConfigSummary): Group {
  if (c.camera) return "flight";
  if (c.name.startsWith("HIL_") || /\/(Camera_logger|run_outputs)\//.test(c.data_file ?? "")) return "hil";
  return "other";
}

function NowCard({ s, boardKey }: { s: Snapshot; boardKey: string }) {
  const i18n = useI18n();
  const { t, f } = i18n;
  const a = s.active;
  const build = (s.report.builds?.builds ?? []).find((b) => !b.alias_of && b.name === a?.unit_build);
  const bin = build?.binaries[0];
  const cfg = (s.report.builds?.builds ?? []).flatMap((b) => b.configs).find((c) => c.path === a?.config_real);
  const check = s.readiness.checks.find((c) => c.id === "config");
  const mode = check?.params.mode === "camera" ? t.check["config.camera"] : check?.params.mode === "dataset" ? t.check["config.dataset"] : "";
  void boardKey;
  return (
    <Card title={t.software.now} icon={<Play className="size-4 text-ok" />}>
      <div className="grid grid-cols-1 gap-x-8 gap-y-3 md:grid-cols-2">
        <div>
          <div className="text-[11.5px] text-dim">{t.software.build}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-2">
            {build ? <Mono className="text-[15px] font-semibold">{build.name}</Mono> : <span className="text-dim">—</span>}
            {build && (
              <span className="inline-flex items-center gap-1 text-[12.5px] text-muted">
                <GitCommitHorizontal className="size-3.5 text-dim" />
                <Mono copy>{shortHash(commitOf(build), 8)}</Mono>
              </span>
            )}
          </div>
          <div className="mt-0.5 text-[12px] text-muted">
            {bin ? `${t.builds.built} ${f.date(bin.mtime)}` : ""}
            {build && opencvOf(build) ? ` · OpenCV ${opencvOf(build)}` : ""}
          </div>
        </div>
        <div>
          <div className="text-[11.5px] text-dim">{t.software.config}</div>
          <div className="mt-0.5 flex flex-wrap items-center gap-2">
            {a?.config_name ? <Mono className="text-[15px] font-semibold" title={a.config_real ?? undefined}>{a.config_name}</Mono> : <span className="text-dim">—</span>}
            {a?.config_label && <Badge tone="accent">{a.config_label}</Badge>}
            {mode && <Badge>{mode}</Badge>}
          </div>
          {cfg?.lens && cfg.lens[0] != null && (
            <div className="mt-0.5 text-[12px] text-muted">{i18n.fill(t.software.lens, { cx: f.num(cfg.lens[0], 1), cy: f.num(cfg.lens[1] ?? null, 1) })}</div>
          )}
        </div>
      </div>
    </Card>
  );
}

function ConfigRow({
  c,
  active,
  selected,
  build,
  serviceBuild,
  picked,
  lock,
  onPick,
  onSelect,
  onActivate,
}: {
  c: ConfigSummary;
  active: boolean;
  selected: boolean;
  build: string;
  serviceBuild: string | null;
  picked: boolean;
  /** Why it cannot be deleted (the service runs it, a run script starts it), if so. */
  lock: string | null;
  onPick: (on: boolean) => void;
  onSelect: () => void;
  onActivate: () => void;
}) {
  const { t, f, fill } = useI18n();
  const ok = c.missing_inputs === 0;
  const short = build.replace("Basir_HIL_", "");
  return (
    <li className={clsx("flex items-center gap-2 rounded-lg px-2", selected ? "bg-accent-soft" : active ? "bg-ok-soft/40" : "hover:bg-raised")}>
      <span title={lock ?? t.ux.cfgs.pick} className="flex">
        {lock ? (
          <Lock className="size-3.5 text-dim" />
        ) : (
          <input type="checkbox" className="size-3.5 accent-[var(--c-accent)]" checked={picked} onChange={(e) => onPick(e.target.checked)} aria-label={`${t.ux.cfgs.pick}: ${c.name}`} />
        )}
      </span>
      <button className="flex min-w-0 flex-1 items-center gap-2.5 py-2 text-start" onClick={onSelect}>
        <FileCog className={clsx("size-4 shrink-0", active ? "text-ok" : "text-dim")} />
        <span className="min-w-0 flex-1">
          <bdi className="mono block truncate text-[12.5px]">{c.name}</bdi>
          <span className="mt-0.5 flex flex-wrap items-center gap-1">
            {active && (
              <Badge tone="ok">
                <Server className="size-3" />
                {t.software.active} · {t.ux.cfgs.service}
              </Badge>
            )}
            {c.label && (
              <Badge tone="accent">
                <Tag className="size-3" />
                {c.label}
              </Badge>
            )}
            {c.lens && c.lens[0] != null && (
              <Badge>
                <bdi className="mono">
                  {f.num(c.lens[0], 0)}/{f.num(c.lens[1] ?? null, 0)}
                </bdi>
              </Badge>
            )}
            {!ok && <Badge tone="crit">{fill(t.software.missing, { n: f.int(c.missing_inputs) })}</Badge>}
            <Badge className={build === serviceBuild ? "opacity-70" : ""} title={fill(t.ux.cfgs.buildOf, { build })}>
              <GitCommitHorizontal className="size-3" />
              <bdi className="mono">{short}</bdi>
            </Badge>
          </span>
        </span>
      </button>
      {!active && ok && (
        <Button size="sm" onClick={onActivate}>
          {build === serviceBuild || !serviceBuild ? t.software.activate : fill(t.ux.cfgs.activateWith, { build: short })}
        </Button>
      )}
    </li>
  );
}

/** A build on the board, for information only: the build is never chosen here (a config brings its own). */
function BuildRow({ b, s, picked, onPick }: { b: Build; s: Snapshot; picked: boolean; onPick: () => void }) {
  const { t, f, fill } = useI18n();
  const a = s.active;
  const running = a?.running_build === b.name || a?.unit_build === b.name;
  const bin = b.binaries[0];
  const runnable = b.configs.filter((c) => c.missing_inputs === 0).length;
  return (
    <li className={clsx("flex items-center gap-3 rounded-lg border px-3 py-2.5", running ? "border-ok/40" : "border-line")}>
      <input type="checkbox" className="size-4 accent-[var(--c-accent)]" checked={picked} onChange={onPick} aria-label={t.builds.pickTwo} title={t.builds.pickTwo} />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <Mono className="text-[13.5px] font-semibold">{b.name}</Mono>
          {running && <Badge tone="ok">{t.builds.runningNow}</Badge>}
          {b.run_script?.no_viz === false && <Badge tone="warn">{t.builds.noViz}</Badge>}
        </div>
        <div className="mt-0.5 flex flex-wrap items-center gap-x-3 text-[12px] text-muted">
          <span className="inline-flex items-center gap-1">
            <GitCommitHorizontal className="size-3.5 text-dim" />
            <Mono>{shortHash(commitOf(b), 8)}</Mono>
          </span>
          {bin && (
            <span>
              {t.builds.built} {f.date(bin.mtime, false)}
            </span>
          )}
          {opencvOf(b) && <span>OpenCV {opencvOf(b)}</span>}
          <span>
            {fill(t.builds.configsN, { n: f.int(b.configs.length) })} · {fill(t.builds.runnable, { n: f.int(runnable) })}
          </span>
        </div>
      </div>
    </li>
  );
}

export default function SoftwarePage() {
  const { t, f, fill, dir } = useI18n();
  const board = useBoard();
  const requestAction = useStore((st) => st.requestAction);
  const [showOther, setShowOther] = useState(false);
  const [q, setQ] = useState("");
  const [sel, setSel] = useState<string | null>(null);
  const [pair, setPair] = useState<string[]>([]);
  const [adv, setAdv] = useState(false);
  const [trash, setTrash] = useState<Set<string>>(new Set());
  const s = board?.snapshot;
  const builds = useMemo(() => (s?.report.builds?.builds ?? []).filter((b) => !b.alias_of), [s]);
  const aliases = (s?.report.builds?.builds ?? []).filter((b) => b.alias_of);
  const serviceBuild = s?.active?.unit_build ?? null;
  const activeReal = s?.active?.config_real ?? null;
  const all = useMemo(() => builds.flatMap((b) => b.configs.map((c) => ({ b: b.name, c }))), [builds]);
  const buildNames = useMemo(() => builds.map((b) => b.name), [builds]);
  // the configs a run script starts (through the Basir_HIL link too): they cannot be deleted
  const started = useMemo(() => {
    const all = s?.report.builds?.builds ?? [];
    const real = (p: string) => {
      for (const a of all.filter((x) => x.alias_of)) {
        const to = all.find((x) => x.name === a.alias_of);
        if (to && p.startsWith(`${a.path}/`)) return to.path + p.slice(a.path.length);
      }
      return p;
    };
    const m = new Map<string, string>();
    for (const b of all.filter((x) => !x.alias_of)) {
      const c = b.run_script?.vars.CONFIG;
      if (c) m.set(real(c), b.name);
    }
    return m;
  }, [s]);
  if (!board || !s) return null;
  const match = (c: ConfigSummary) => !q || `${c.name} ${c.label ?? ""}`.toLowerCase().includes(q.toLowerCase());
  // the service build's configs are the ones to choose from; other builds' configs wait behind "other"
  const mine = all.filter(({ b }) => !serviceBuild || b === serviceBuild);
  const group = (g: Group) => mine.filter(({ c }) => groupOf(c) === g && match(c));
  const flight = group("flight").sort((x, y) => Number(!!y.c.label) - Number(!!x.c.label) || x.c.name.localeCompare(y.c.name));
  const hil = group("hil").sort((x, y) => (y.c.mtime ?? 0) - (x.c.mtime ?? 0));
  const other = [...group("other"), ...all.filter(({ b, c }) => serviceBuild && b !== serviceBuild && match(c))].sort((x, y) => x.c.name.localeCompare(y.c.name) || x.b.localeCompare(y.b));
  const selected = all.find(({ c }) => c.path === sel)?.c ?? null;
  const togglePair = (name: string) => setPair((p) => (p.includes(name) ? p.filter((x) => x !== name) : [...p.slice(-1), name]));
  const hist = Object.entries(s.report.builds?.history ?? {}).flatMap(([, lines]) => lines).slice(-8).reverse();
  const lockOf = (c: ConfigSummary): string | null =>
    c.path === activeReal ? t.ux.cfgs.locked : started.has(c.path) ? fill(t.ux.cfgs.usedBy, { build: started.get(c.path) ?? "" }) : null;
  const picked = all.filter(({ c }) => trash.has(c.path) && !lockOf(c)).map(({ c }) => c.path);
  const removeConfigs = () =>
    requestAction(board.key, { kind: "delete_configs", configs: picked }, (out) => {
      if (!out.ok) return;
      setTrash(new Set());
      if (sel && picked.includes(sel)) setSel(null);
    });
  const section = (title: string, items: typeof flight) =>
    items.length > 0 && (
      <div>
        <h3 className="mb-1.5 px-2 text-[12.5px] font-semibold text-muted">
          {title} <span className="font-normal text-dim">({f.int(items.length)})</span>
        </h3>
        <ul>
          {items.map(({ b, c }) => (
            <ConfigRow
              key={c.path}
              c={c}
              build={b}
              serviceBuild={serviceBuild}
              active={c.path === activeReal}
              selected={sel === c.path}
              picked={trash.has(c.path)}
              lock={lockOf(c)}
              onPick={(on) =>
                setTrash((cur) => {
                  const n = new Set(cur);
                  if (on) n.add(c.path);
                  else n.delete(c.path);
                  return n;
                })
              }
              onSelect={() => setSel(sel === c.path ? null : c.path)}
              onActivate={() => requestAction(board.key, { kind: "activate", config: c.path })}
            />
          ))}
        </ul>
      </div>
    );
  return (
    <div className="space-y-5">
      <div>
        <h1 className="text-[22px] font-bold leading-tight">{t.software.title}</h1>
        <p className="mt-1 text-[13px] text-muted">{t.software.subtitle}</p>
      </div>
      <SetupCard boardKey={board.key} />
      <NowCard s={s} boardKey={board.key} />
      <Card
        title={t.software.configs}
        icon={<FileCog className="size-4" />}
        actions={
          <div className="flex items-center gap-2">
            {picked.length > 0 && (
              <Button size="sm" variant="danger" icon={<Trash2 className="size-3.5" />} onClick={removeConfigs}>
                {fill(t.ux.cfgs.delete, { n: f.int(picked.length) })}
              </Button>
            )}
            <div className="relative">
              <Search className="pointer-events-none absolute start-2.5 top-1.5 size-4 text-dim" />
              <input className={clsx(inputCls, "h-7 w-44 ps-8 text-[12.5px]")} placeholder={t.software.searchPh} value={q} onChange={(e) => setQ(e.target.value)} />
            </div>
          </div>
        }
      >
        <div className="space-y-4">
          {section(t.software.flight, flight)}
          {section(t.software.hilConfigs, hil)}
          {other.length > 0 && (
            <div>
              <button className="px-2 text-[12.5px] text-muted hover:text-fg" onClick={() => setShowOther(!showOther)}>
                {showOther ? t.software.hideLegacy : fill(t.software.showLegacy, { n: f.int(other.length) })}
              </button>
              {showOther && <div className="mt-2">{section(t.software.legacyNote, other)}</div>}
            </div>
          )}
          {flight.length + hil.length + other.length === 0 && <div className="text-[13px] text-muted">{t.common.noData}</div>}
          <p className="px-2 text-[11.5px] text-dim">{t.ux.cfgs.trashNote}</p>
        </div>
      </Card>
      {pair.length === 2 && (s.comparison ? <FeatureMatrix c={s.comparison} pair={[pair[0], pair[1]]} /> : <Card>{t.builds.noScan}</Card>)}
      {selected && <ConfigViewer s={s} boardKey={board.key} summary={selected} builds={buildNames} />}
      <div>
        <button className="flex items-center gap-1.5 text-[13px] font-medium text-muted hover:text-fg" onClick={() => setAdv(!adv)} aria-expanded={adv}>
          <ChevronDown className={clsx("size-4 transition-transform", adv && "rotate-180")} />
          <History className="size-4" />
          {t.software.advanced}: {t.ux.cfgs.buildsTitle}
        </button>
        {adv && (
          <div className="mt-3 space-y-3">
            <p className="text-[12.5px] text-muted">{t.ux.cfgs.buildsNote}</p>
            {builds.length === 0 ? (
              <div className="text-[13px] text-muted">{t.common.noData}</div>
            ) : (
              <>
                <p className="text-[12px] text-dim">{t.builds.compareHint}</p>
                <ul className="space-y-2">
                  {builds.map((b) => (
                    <BuildRow key={b.name} b={b} s={s} picked={pair.includes(b.name)} onPick={() => togglePair(b.name)} />
                  ))}
                </ul>
              </>
            )}
            {aliases.length > 0 && (
              <div className="text-[11.5px] text-dim">
                {aliases.map((a) => (
                  <span key={a.name} className="me-3">
                    <bdi className="mono">{a.name}</bdi> {dir === "rtl" ? "←" : "→"} <bdi className="mono">{a.alias_of}</bdi>
                  </span>
                ))}
              </div>
            )}
            {hist.length > 0 && (
              <div>
                <div className="mb-1 text-[12.5px] font-semibold text-muted">{t.builds.history}</div>
                <ol className="space-y-1 text-[12.5px] text-muted">
                  {hist.map((l, i) => (
                    <li key={i}>
                      <bdi className="mono">{l}</bdi>
                    </li>
                  ))}
                </ol>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
