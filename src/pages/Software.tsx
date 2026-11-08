import clsx from "clsx";
import { ChevronDown, FileCog, GitCommitHorizontal, Lock, Search, Settings2, Trash2 } from "lucide-react";
import { useMemo, useState } from "react";

import { SetupCard } from "../components/Setup";
import { ConfigAdvanced, ConfigViewer, FeatureMatrix } from "../components/SoftwareParts";
import { Badge, Button, Card, inputCls, Mono } from "../components/ui";
import { useI18n } from "../i18n";
import { shortHash } from "../lib/format";
import { useBoard, useStore } from "../lib/store";
import type { Build, ConfigSummary, Snapshot } from "../lib/types";

// The software page, kept simple: what runs, the configs with their actions, and everything else behind
// one "Advanced" toggle. It re-renders with every board snapshot (every few seconds) but shows the same
// thing until something real changes: rows keyed by path, nothing cleared or replaced by a loader.

function commitOf(b: Build): string | null {
  const rel = b.release && typeof b.release.commit === "string" ? (b.release.commit as string) : null;
  return b.git?.commit ?? rel ?? b.deployed_commit ?? b.commit_from_name ?? null;
}

type Group = "flight" | "hil" | "other";

function groupOf(c: ConfigSummary): Group {
  if (c.camera) return "flight";
  if (c.name.startsWith("HIL_") || /\/(Camera_logger|run_outputs)\//.test(c.data_file ?? "")) return "hil";
  return "other";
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
    <Card>
      <div className="flex flex-wrap items-center gap-x-8 gap-y-2" data-section="now">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="text-[12px] text-dim">{t.software.build}</span>
          <Mono className="text-[14px] font-semibold">{build?.name ?? a?.unit_build ?? null}</Mono>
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
          <Mono className="text-[14px] font-semibold">{a?.config_name ?? null}</Mono>
          {a?.config_label && <Badge tone="accent">{a.config_label}</Badge>}
          {(mode === "camera" || mode === "dataset") && <Badge>{t.check[`config.${mode}`]}</Badge>}
        </div>
      </div>
    </Card>
  );
}

function ConfigRow({
  c,
  active,
  open,
  build,
  serviceBuild,
  picked,
  lock,
  onPick,
  onOpen,
  onActivate,
}: {
  c: ConfigSummary;
  active: boolean;
  open: boolean;
  build: string;
  serviceBuild: string | null;
  picked: boolean;
  /** Why it cannot be deleted (the service runs it, a run script starts it), if so. */
  lock: string | null;
  onPick: (on: boolean) => void;
  onOpen: () => void;
  onActivate: () => void;
}) {
  const { t, f, fill } = useI18n();
  const ok = c.missing_inputs === 0;
  const short = build.replace("Basir_HIL_", "");
  return (
    <li className={clsx("flex items-center gap-2 rounded-lg px-2 py-1", open ? "bg-accent-soft" : "hover:bg-raised")} data-config={c.path}>
      <span title={lock ?? t.ux.cfgs.pick} className="flex w-4 shrink-0 justify-center">
        {lock ? (
          <Lock className="size-3.5 text-dim" />
        ) : (
          <input type="checkbox" className="size-3.5 accent-[var(--c-accent)]" checked={picked} onChange={(e) => onPick(e.target.checked)} aria-label={`${t.ux.cfgs.pick}: ${c.name}`} />
        )}
      </span>
      <button className="flex min-w-0 flex-1 flex-wrap items-center gap-1.5 py-1 text-start" onClick={onOpen} aria-expanded={open}>
        <FileCog className={clsx("size-4 shrink-0", active ? "text-ok" : "text-dim")} />
        <bdi className="mono min-w-0 truncate text-[12.5px]">{c.name}</bdi>
        {active && <Badge tone="ok">{t.software.active}</Badge>}
        {c.label && <Badge tone="accent">{c.label}</Badge>}
        {!ok && <Badge tone="crit">{fill(t.software.missing, { n: f.int(c.missing_inputs) })}</Badge>}
        {serviceBuild && build !== serviceBuild && (
          <Badge title={fill(t.ux.cfgs.buildOf, { build })}>
            <bdi className="mono">{short}</bdi>
          </Badge>
        )}
      </button>
      <Button size="sm" variant="ghost" icon={<Settings2 className="size-3.5" />} onClick={onOpen}>
        {t.ux.sw.settings}
      </Button>
      {!active && ok && (
        <Button size="sm" onClick={onActivate}>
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
    <li className={clsx("flex items-center gap-3 rounded-lg border px-3 py-2", running ? "border-ok/40" : "border-line")}>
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
  const [showOther, setShowOther] = useState(false);
  const [q, setQ] = useState("");
  const [sel, setSel] = useState<string | null>(null);
  const [pair, setPair] = useState<string[]>([]);
  const [adv, setAdv] = useState(false);
  const [trash, setTrash] = useState<Set<string>>(new Set());
  const s = board?.snapshot;
  const builds = useMemo(() => (s?.report.builds?.builds ?? []).filter((b) => !b.alias_of), [s]);
  const serviceBuild = s?.active?.unit_build ?? null;
  const activeReal = s?.active?.config_real ?? null;
  const all = useMemo(() => builds.flatMap((b) => b.configs.map((c) => ({ b: b.name, c }))), [builds]);
  // the configs a run script starts (through the Basir_HIL link too): they cannot be deleted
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
  const match = (c: ConfigSummary) => !q || `${c.name} ${c.label ?? ""}`.toLowerCase().includes(q.toLowerCase());
  // the service build's configs, the running one first; other builds' configs wait behind "other"
  const mine = all.filter(({ b }) => !serviceBuild || b === serviceBuild);
  const rank = (c: ConfigSummary) => (c.path === activeReal ? 0 : groupOf(c) === "flight" ? 1 : groupOf(c) === "hil" ? 2 : 3);
  const main = mine
    .filter(({ c }) => groupOf(c) !== "other" || c.path === activeReal)
    .filter(({ c }) => match(c))
    .sort((x, y) => rank(x.c) - rank(y.c) || (rank(x.c) === 2 ? (y.c.mtime ?? 0) - (x.c.mtime ?? 0) : x.c.name.localeCompare(y.c.name)));
  const other = [...mine.filter(({ c }) => groupOf(c) === "other" && c.path !== activeReal), ...all.filter(({ b }) => serviceBuild && b !== serviceBuild)]
    .filter(({ c }) => match(c))
    .sort((x, y) => x.c.name.localeCompare(y.c.name) || x.b.localeCompare(y.b));
  const selected = all.find(({ c }) => c.path === sel) ?? null;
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
  const rows = (items: typeof main) => (
    <ul>
      {items.map(({ b, c }) => (
        <ConfigRow
          key={c.path}
          c={c}
          build={b}
          serviceBuild={serviceBuild}
          active={c.path === activeReal}
          open={sel === c.path}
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
          onOpen={() => setSel(sel === c.path ? null : c.path)}
          onActivate={() => requestAction(board.key, { kind: "activate", config: c.path })}
        />
      ))}
    </ul>
  );
  return (
    <div className="space-y-4" data-page="software">
      <h1 className="text-[22px] font-bold leading-tight">{t.software.title}</h1>
      <NowCard s={s} />
      <Card
        title={t.software.configs}
        icon={<FileCog className="size-4" />}
        actions={
          <div className="flex items-center gap-2">
            {picked.length > 0 && (
              <Button size="sm" variant="danger" icon={<Trash2 className="size-3.5" />} onClick={removeConfigs}>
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
        <div className="space-y-2" data-section="configs">
          {rows(main)}
          {main.length + other.length === 0 && <div className="text-[13px] text-muted">{t.common.noData}</div>}
          {other.length > 0 && (
            <div>
              <button className="px-2 text-[12.5px] text-muted hover:text-fg" onClick={() => setShowOther(!showOther)} aria-expanded={showOther}>
                {showOther ? t.software.hideLegacy : fill(t.software.showLegacy, { n: f.int(other.length) })}
              </button>
              {showOther && <div className="mt-1">{rows(other)}</div>}
            </div>
          )}
        </div>
      </Card>
      {selected && <ConfigViewer key={selected.c.path} s={s} boardKey={board.key} summary={selected.c} />}
      <section data-section="advanced">
        <button className="flex items-center gap-1.5 text-[13px] font-medium text-muted hover:text-fg" onClick={() => setAdv(!adv)} aria-expanded={adv}>
          <ChevronDown className={clsx("size-4 transition-transform", adv && "rotate-180")} />
          {t.ux.sw.advanced}
        </button>
        {adv && (
          <div className="mt-3 space-y-4">
            <SetupCard boardKey={board.key} />
            {selected && <ConfigAdvanced key={selected.c.path} s={s} boardKey={board.key} summary={selected.c} builds={builds.map((b) => b.name)} />}
            <Card title={t.ux.cfgs.buildsTitle} icon={<GitCommitHorizontal className="size-4" />}>
              {builds.length === 0 ? (
                <div className="text-[13px] text-muted">{t.common.noData}</div>
              ) : (
                <ul className="space-y-2">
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
    </div>
  );
}
