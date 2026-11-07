import clsx from "clsx";
import { ArrowLeftRight, Check, CheckCircle2, CircleAlert, FileText, GitCompareArrows, Minus, PenLine, Play, X } from "lucide-react";
import { useEffect, useState } from "react";

import { useI18n } from "../i18n";
import { api, asError } from "../lib/api";
import { useStore } from "../lib/store";
import type { CfgDiff, Comparison, Compatibility, ConfigSummary, Snapshot } from "../lib/types";
import { ConfigSettingsForm } from "./ConfigSettings";
import { Badge, Button, Card, inputCls, Mono, Segmented, Switch, Td, Th } from "./ui";

/** The config text, one row per line: comments dimmed, keys and values set apart, problems marked. */
export function ConfigText({ text, unknown, duplicates, missingPaths }: { text: string; unknown: Set<string>; duplicates: Set<string>; missingPaths: Set<string> }) {
  const lines = text.split("\n");
  let section = "";
  return (
    <div className="max-h-[620px] overflow-auto rounded-lg border border-line bg-bg/60 py-2 text-[12.5px] leading-[1.7]" dir="ltr">
      {lines.map((raw, i) => {
        const line = raw.trim();
        let body: React.ReactNode;
        let mark: "unknown" | "dup" | "missing" | null = null;
        if (!line) body = <span>&nbsp;</span>;
        else if (line.startsWith("#") || line.startsWith(";")) body = <span className="text-dim italic">{raw}</span>;
        else if (line.startsWith("[") && line.endsWith("]")) {
          section = line.slice(1, -1).trim();
          body = <span className="font-semibold text-accent">{raw}</span>;
        } else {
          const eq = raw.indexOf("=");
          if (eq < 0) body = <span>{raw}</span>;
          else {
            const key = raw.slice(0, eq);
            const rest = raw.slice(eq + 1);
            const full = section ? `${section}.${key.trim()}` : key.trim();
            const cpos = (() => {
              const a = rest.indexOf("#");
              const b = rest.indexOf(";");
              return a < 0 ? b : b < 0 ? a : Math.min(a, b);
            })();
            const value = cpos >= 0 ? rest.slice(0, cpos) : rest;
            const comment = cpos >= 0 ? rest.slice(cpos) : "";
            if (unknown.has(full)) mark = "unknown";
            else if (duplicates.has(full)) mark = "dup";
            else if (missingPaths.has(value.trim())) mark = "missing";
            body = (
              <>
                <span className={clsx(mark === "unknown" ? "text-warn line-through decoration-warn/60" : "text-info")}>{key}</span>
                <span className="text-dim">=</span>
                <span className={clsx(mark === "missing" ? "text-crit" : "text-fg")}>{value}</span>
                {comment && <span className="text-dim italic">{comment}</span>}
              </>
            );
          }
        }
        return (
          <div
            key={i}
            className={clsx(
              "cfg-line flex gap-3 whitespace-pre px-2 font-mono",
              mark === "unknown" && "bg-warn-soft",
              mark === "dup" && "bg-info-soft",
              mark === "missing" && "bg-crit-soft",
            )}
          >
            <span className="w-8 shrink-0 select-none text-end text-dim/70">{i + 1}</span>
            <span className="min-w-0">{body}</span>
          </div>
        );
      })}
    </div>
  );
}

export function PathsTable({ c }: { c: ConfigSummary }) {
  const { t } = useI18n();
  const paths = c.paths ?? [];
  return (
    <div className="overflow-x-auto">
      <table className="w-full">
        <thead className="border-b border-line">
          <tr>
            <Th>key</Th>
            <Th>{t.common.path}</Th>
            <Th />
          </tr>
        </thead>
        <tbody>
          {paths.map((p) => (
            <tr key={p.key} className="border-b border-line/50 last:border-0">
              <Td>
                <Mono>{p.key}</Mono>
              </Td>
              <Td>
                <Mono copy>{p.path}</Mono>
              </Td>
              <Td className="text-end">
                <div className="flex justify-end gap-1">
                  <Badge>{t.software.kinds[p.kind] ?? p.kind}</Badge>
                  {p.kind === "disabled" ? null : p.exists ? (
                    <Badge tone="ok">{t.software.pathOk}</Badge>
                  ) : (
                    <Badge tone={p.kind === "input" || p.kind === "device" ? "crit" : "neutral"}>{t.software.pathMissing}</Badge>
                  )}
                </div>
              </Td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function DiffView({ d }: { d: CfgDiff }) {
  const { t, f } = useI18n();
  if (!d.changed.length && !d.added.length && !d.removed.length) return <div className="text-[13px] text-ok">{t.software.same}</div>;
  const Row = ({ k, a, b, tone }: { k: string; a?: string; b?: string; tone: "warn" | "ok" | "crit" }) => (
    <tr className="border-b border-line/50 last:border-0">
      <Td>
        <Mono>{k}</Mono>
      </Td>
      <Td className={clsx(tone === "crit" && "text-crit")}>
        <Mono>{a ?? null}</Mono>
      </Td>
      <Td className={clsx(tone === "ok" && "text-ok", tone === "warn" && "text-warn")}>
        <Mono>{b ?? null}</Mono>
      </Td>
    </tr>
  );
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap gap-1.5">
        <Badge tone="warn">{f.int(d.changed.length)} {t.software.changed}</Badge>
        <Badge tone="ok">{f.int(d.added.length)} {t.software.added}</Badge>
        <Badge tone="crit">{f.int(d.removed.length)} {t.software.removed}</Badge>
      </div>
      <div className="max-h-[420px] overflow-auto">
        <table className="w-full">
          <tbody>
            {d.changed.map(([k, a, b]) => <Row key={k} k={k} a={a} b={b} tone="warn" />)}
            {d.added.map(([k, b]) => <Row key={k} k={k} b={b} tone="ok" />)}
            {d.removed.map(([k, a]) => <Row key={k} k={k} a={a} tone="crit" />)}
          </tbody>
        </table>
      </div>
    </div>
  );
}

export function EditValue({ keys, onPlan }: { keys: string[]; onPlan: (key: string, value: string) => void }) {
  const { t } = useI18n();
  const [k, setK] = useState("");
  const [v, setV] = useState("");
  return (
    <form
      className="flex flex-wrap items-end gap-2"
      onSubmit={(e) => {
        e.preventDefault();
        if (k && v) onPlan(k, v);
      }}
    >
      <label className="min-w-0 flex-1">
        <span className="mb-1 block text-[12px] text-muted">{t.software.key}</span>
        <input className={clsx(inputCls, "mono h-8")} dir="ltr" list="cfg-keys" value={k} onChange={(e) => setK(e.target.value)} placeholder="map.lens_cx" />
        <datalist id="cfg-keys">
          {keys.map((x) => (
            <option key={x} value={x} />
          ))}
        </datalist>
      </label>
      <label className="w-40">
        <span className="mb-1 block text-[12px] text-muted">{t.software.value}</span>
        <input className={clsx(inputCls, "mono h-8")} dir="ltr" value={v} onChange={(e) => setV(e.target.value)} />
      </label>
      <Button size="sm" type="submit" disabled={!k || !v} icon={<PenLine className="size-3.5" />}>
        {t.software.editValue}
      </Button>
    </form>
  );
}

export function ConfigViewer({ s, boardKey, summary, builds }: { s: Snapshot; boardKey: string; summary: ConfigSummary; builds: string[] }) {
  const { t, f, fill } = useI18n();
  const toast = useStore((st) => st.toast);
  const requestAction = useStore((st) => st.requestAction);
  const [editing, setEditing] = useState(false);
  const ownBuild = (s.report.builds?.builds ?? []).find((b) => !b.alias_of && b.configs.some((c) => c.path === summary.path))?.name ?? null;
  const isActive = s.active?.config_real === summary.path;
  const [full, setFull] = useState<ConfigSummary | null>(summary.text ? summary : null);
  const [loading, setLoading] = useState(false);
  const [tab, setTab] = useState<"settings" | "text" | "files" | "diff">("settings");
  const [compat, setCompat] = useState<Record<string, Compatibility>>({});
  const [other, setOther] = useState<string>("");
  const [diff, setDiff] = useState<CfgDiff | null>(null);
  const allConfigs = (s.report.builds?.builds ?? []).filter((b) => !b.alias_of).flatMap((b) => b.configs.map((c) => ({ b: b.name, c })));

  useEffect(() => {
    setFull(summary.text ? summary : null);
    setCompat({});
    setDiff(null);
    setOther("");
    let cancelled = false;
    const load = async () => {
      setLoading(true);
      try {
        const c = summary.text ? summary : await api.readConfig(boardKey, summary.path);
        if (cancelled) return;
        setFull(c.text ? c : null);
        const out: Record<string, Compatibility> = {};
        for (const b of builds) {
          try {
            out[b] = await api.compat(boardKey, summary.path, b);
          } catch {
            /* a build without a scanned binary has no answer */
          }
        }
        if (!cancelled) setCompat(out);
      } catch (e) {
        if (!cancelled) toast({ kind: "error", title: asError(e).message });
      } finally {
        if (!cancelled) setLoading(false);
      }
    };
    void load();
    return () => {
      cancelled = true;
    };
  }, [summary, boardKey, builds, toast]);

  useEffect(() => {
    if (!other) return;
    void api.diff(boardKey, summary.path, other).then(setDiff).catch((e) => toast({ kind: "error", title: asError(e).message }));
  }, [other, boardKey, summary.path, toast]);

  const activeBuild = s.active?.unit_build ?? "";
  const unknown = new Set(compat[activeBuild]?.unknown_keys ?? []);
  const dups = new Set(summary.duplicates);
  const missing = new Set((full?.paths ?? []).filter((p) => !p.exists && p.kind === "input").map((p) => p.value));
  return (
    <Card
      title={
        <span className="flex items-center gap-2">
          <Mono>{summary.name}</Mono>
          {summary.label && <Badge tone="accent">{summary.label}</Badge>}
        </span>
      }
      icon={<FileText className="size-4" />}
      actions={
        <Segmented
          value={tab}
          onChange={setTab}
          options={[
            { value: "settings", label: t.settings.tab },
            { value: "text", label: t.software.text },
            { value: "files", label: t.software.files },
            { value: "diff", label: t.software.diffTitle },
          ]}
        />
      }
    >
      <div className="mb-3 flex flex-wrap items-center gap-2 text-[12px] text-muted">
        <span>{f.bytes(summary.size)}</span>·<span>{f.date(summary.mtime)}</span>·<Mono>{summary.md5?.slice(0, 8) ?? null}</Mono>·
        <span>{f.int(summary.n_keys)} {t.software.keys}</span>
        {summary.duplicates.length > 0 && <Badge tone="info">{f.int(summary.duplicates.length)} {t.software.duplicate}</Badge>}
      </div>
      <div className="mb-3 flex flex-wrap gap-2">
        {ownBuild && !isActive && (
          <Button size="sm" variant="primary" icon={<Play className="size-3.5" />} onClick={() => requestAction(boardKey, { kind: "activate", config: summary.path })}>
            {t.software.activate}
          </Button>
        )}
        <Button size="sm" variant={editing ? "secondary" : "ghost"} icon={<PenLine className="size-3.5" />} onClick={() => setEditing(!editing)}>
          {t.software.editValue}
        </Button>
      </div>
      {editing && (
        <div className="mb-3 rounded-lg border border-line bg-raised/40 p-3">
          <EditValue
            keys={Object.keys(full?.kv ?? summary.kv ?? {})}
            onPlan={(key, value) => requestAction(boardKey, { kind: "set_config_values", config: summary.path, changes: [{ key, value }] })}
          />
        </div>
      )}
      {Object.keys(compat).length > 0 && (
        <div className="mb-3 rounded-lg border border-line bg-raised/50 p-3">
          <div className="mb-2 text-[12.5px] font-semibold text-muted">{t.software.compat}</div>
          <div className="flex flex-col gap-1.5">
            {Object.entries(compat).map(([b, c]) => {
              const n = c.unknown_keys.length;
              return (
                <div key={b} className="flex flex-wrap items-center gap-2 text-[12.5px]">
                  {n ? <CircleAlert className="size-4 text-warn" /> : <CheckCircle2 className="size-4 text-ok" />}
                  <Mono>{b}</Mono>
                  <span className={n ? "text-warn" : "text-ok"}>{n ? fill(t.software.compatIgnored, { n: f.int(n) }) : t.software.compatOk}</span>
                  {n > 0 && (
                    <span className="flex flex-wrap gap-1">
                      {c.unknown_keys.slice(0, 6).map((k) => (
                        <Badge key={k} tone="warn">
                          <bdi className="mono">{k}</bdi>
                        </Badge>
                      ))}
                    </span>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      )}
      {tab === "settings" && <ConfigSettingsForm boardKey={boardKey} summary={summary} />}
      {tab === "text" &&
        (full?.text ? (
          <ConfigText text={full.text} unknown={unknown} duplicates={dups} missingPaths={missing} />
        ) : (
          <div className="flex items-center gap-3 rounded-lg border border-dashed border-line p-6 text-[13px] text-muted">
            {loading ? t.common.loading : t.software.noText}
          </div>
        ))}
      {tab === "files" && (full ? <PathsTable c={full} /> : <div className="text-[13px] text-muted">{loading ? t.common.loading : t.software.noText}</div>)}
      {tab === "diff" && (
        <div className="space-y-3">
          <label className="flex items-center gap-2 text-[13px]">
            <GitCompareArrows className="size-4 text-muted" />
            {t.software.compareWith}
            <select className={clsx(inputCls, "mono h-8 max-w-md")} dir="ltr" value={other} onChange={(e) => setOther(e.target.value)}>
              <option value="">—</option>
              {allConfigs
                .filter(({ c }) => c.path !== summary.path)
                .map(({ b, c }) => (
                  <option key={c.path} value={c.path}>
                    {b.replace("Basir_HIL_", "")} / {c.name}
                  </option>
                ))}
            </select>
          </label>
          {diff && <DiffView d={diff} />}
        </div>
      )}

    </Card>
  );
}


function Mark({ v }: { v: boolean | null }) {
  if (v === null) return <Minus className="mx-auto size-4 text-dim" />;
  return v ? <Check className="mx-auto size-4 text-ok" /> : <X className="mx-auto size-4 text-crit/80" />;
}

/** The feature matrix of exactly two builds: what one has and the other lacks, differences first. */
export function FeatureMatrix({ c, pair }: { c: Comparison; pair: [string, string] }) {
  const { t } = useI18n();
  const [onlyDiff, setOnlyDiff] = useState(true);
  const ix = pair.map((b) => c.builds.indexOf(b));
  if (ix.some((i) => i < 0)) return null;
  const groups = ["matcher", "stage", "io", "fix", "runtime"] as const;
  const rows = c.features
    .map((r) => ({ ...r, vals: ix.map((i) => r.values[i]), differs: r.values[ix[0]] !== r.values[ix[1]] }))
    .filter((r) => !onlyDiff || r.differs);
  const keyDiffs = c.key_differences.filter((k) => k.present[ix[0]] !== k.present[ix[1]]);
  const noDiff = rows.length === 0 && keyDiffs.length === 0;
  return (
    <Card
      title={`${t.builds.compareTitle}: ${pair[0].replace("Basir_HIL_", "")} ⇄ ${pair[1].replace("Basir_HIL_", "")}`}
      icon={<ArrowLeftRight className="size-4" />}
      actions={<Switch checked={onlyDiff} onChange={setOnlyDiff} label={t.builds.onlyDiff} />}
      pad={false}
    >
      {noDiff ? (
        <div className="p-4 text-[13px] text-ok">{t.builds.noDiff}</div>
      ) : (
        <div className="overflow-x-auto p-2">
          <table className="w-full">
            <thead className="border-b border-line">
              <tr>
                <Th />
                {pair.map((b, k) => (
                  <Th key={b} className="text-center">
                    <div className="mono text-[12px] text-fg">{b.replace("Basir_HIL_", "")}</div>
                    <div className="text-[11px] font-normal text-dim">
                      OpenCV <bdi className="mono">{c.opencv[ix[k]] ?? "—"}</bdi>
                    </div>
                  </Th>
                ))}
              </tr>
            </thead>
            <tbody>
              {groups.map((g) => {
                const gr = rows.filter((r) => r.group === g);
                if (!gr.length) return null;
                return [
                  <tr key={`h-${g}`}>
                    <td colSpan={3} className="px-3 pb-1 pt-3 text-[11.5px] font-semibold text-dim">
                      {t.builds.groups[g]}
                    </td>
                  </tr>,
                  ...gr.map((r) => (
                    <tr key={r.id} className={clsx("border-b border-line/50 last:border-0", r.differs && "bg-warn-soft/50")}>
                      <Td className="text-[13px]">{t.features[r.id] ?? r.id}</Td>
                      {r.vals.map((v, i) => (
                        <Td key={i} className="text-center">
                          <Mark v={v} />
                        </Td>
                      ))}
                    </tr>
                  )),
                ];
              })}
            </tbody>
          </table>
        </div>
      )}
      {keyDiffs.length > 0 && (
        <div className="border-t border-line p-4">
          <h4 className="text-[13px] font-semibold">{t.builds.keyDiff}</h4>
          <p className="mt-1 text-[12.5px] text-muted">{t.builds.keyDiffNote}</p>
          <table className="mt-2 w-full">
            <tbody>
              {keyDiffs.map((k) => (
                <tr key={k.key} className="border-b border-line/50 last:border-0">
                  <Td>
                    <Mono>{k.key}</Mono>
                  </Td>
                  {ix.map((i, n) => (
                    <Td key={n} className="text-center">
                      <Mark v={k.present[i]} />
                    </Td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Card>
  );
}
