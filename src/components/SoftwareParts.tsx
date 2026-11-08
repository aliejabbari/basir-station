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

/** A config's full text (and parsed keys), read once per opening and again only when the file changes on
 * the board (its md5): board snapshots arrive every few seconds and must not reload or clear it. */
function useConfigText(boardKey: string, summary: ConfigSummary, wanted: boolean) {
  const toast = useStore((st) => st.toast);
  const [full, setFull] = useState<ConfigSummary | null>(summary.text ? summary : null);
  const [loading, setLoading] = useState(false);
  const version = summary.md5 ?? String(summary.mtime ?? "");
  const path = summary.path;
  useEffect(() => {
    if (!wanted) return;
    let gone = false;
    setLoading(true);
    // the text shown stays until the new one is in
    api
      .readConfig(boardKey, path)
      .then((c) => !gone && c.text && setFull(c))
      .catch((e) => !gone && toast({ kind: "error", title: asError(e).message }))
      .finally(() => !gone && setLoading(false));
    return () => {
      gone = true;
    };
  }, [boardKey, path, version, wanted, toast]);
  return { full, loading };
}

/** The config the operator opened: its settings (the default) or its text, and making it active. */
export function ConfigViewer({ s, boardKey, summary }: { s: Snapshot; boardKey: string; summary: ConfigSummary }) {
  const { t } = useI18n();
  const requestAction = useStore((st) => st.requestAction);
  const ownBuild = (s.report.builds?.builds ?? []).find((b) => !b.alias_of && b.configs.some((c) => c.path === summary.path))?.name ?? null;
  const isActive = s.active?.config_real === summary.path;
  const [tab, setTab] = useState<"settings" | "text">("settings");
  const { full, loading } = useConfigText(boardKey, summary, tab === "text");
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
        <div className="flex items-center gap-2">
          {ownBuild && !isActive && summary.missing_inputs === 0 && (
            <Button size="sm" variant="primary" icon={<Play className="size-3.5" />} onClick={() => requestAction(boardKey, { kind: "activate", config: summary.path })}>
              {t.software.activate}
            </Button>
          )}
          <Segmented
            value={tab}
            onChange={setTab}
            options={[
              { value: "settings", label: t.settings.tab },
              { value: "text", label: t.software.text },
            ]}
          />
        </div>
      }
    >
      <div data-section="viewer">
        {tab === "settings" && <ConfigSettingsForm boardKey={boardKey} summary={summary} />}
        {tab === "text" &&
          (full?.text ? (
            <ConfigText text={full.text} unknown={new Set()} duplicates={new Set(summary.duplicates)} missingPaths={missing} />
          ) : (
            <div className="flex min-h-24 items-center gap-3 rounded-lg border border-dashed border-line p-6 text-[13px] text-muted">{loading ? t.common.loading : t.software.noText}</div>
          ))}
      </div>
    </Card>
  );
}

/** The opened config's advanced tools (inside the page's Advanced section): which builds read its keys,
 * its files on the board, a comparison with another config, and changing any key by name. */
export function ConfigAdvanced({ s, boardKey, summary, builds }: { s: Snapshot; boardKey: string; summary: ConfigSummary; builds: string[] }) {
  const { t, f, fill } = useI18n();
  const toast = useStore((st) => st.toast);
  const requestAction = useStore((st) => st.requestAction);
  const { full } = useConfigText(boardKey, summary, true);
  const [compat, setCompat] = useState<Record<string, Compatibility>>({});
  const [other, setOther] = useState<string>("");
  const [diff, setDiff] = useState<CfgDiff | null>(null);
  const version = summary.md5 ?? String(summary.mtime ?? "");
  const buildsKey = builds.join("|");
  const allConfigs = (s.report.builds?.builds ?? []).filter((b) => !b.alias_of).flatMap((b) => b.configs.map((c) => ({ b: b.name, c })));

  useEffect(() => {
    let gone = false;
    void (async () => {
      const out: Record<string, Compatibility> = {};
      for (const b of buildsKey.split("|").filter(Boolean)) {
        try {
          out[b] = await api.compat(boardKey, summary.path, b);
        } catch {
          /* a build without a scanned binary has no answer */
        }
      }
      if (!gone) setCompat(out);
    })();
    return () => {
      gone = true;
    };
  }, [boardKey, summary.path, version, buildsKey]);

  useEffect(() => {
    if (!other) return;
    let gone = false;
    void api
      .diff(boardKey, summary.path, other)
      .then((d) => !gone && setDiff(d))
      .catch((e) => toast({ kind: "error", title: asError(e).message }));
    return () => {
      gone = true;
    };
  }, [other, boardKey, summary.path, version, toast]);

  return (
    <Card title={<Mono>{summary.name}</Mono>} icon={<FileText className="size-4" />}>
      <div className="space-y-4">
        {Object.keys(compat).length > 0 && (
          <div>
            <div className="mb-1.5 text-[12.5px] font-semibold text-muted">{t.software.compat}</div>
            <div className="flex flex-col gap-1.5">
              {Object.entries(compat).map(([b, c]) => {
                const n = c.unknown_keys.length;
                return (
                  <div key={b} className="flex flex-wrap items-center gap-2 text-[12.5px]">
                    {n ? <CircleAlert className="size-4 text-warn" /> : <CheckCircle2 className="size-4 text-ok" />}
                    <Mono>{b}</Mono>
                    <span className={n ? "text-warn" : "text-ok"}>{n ? fill(t.software.compatIgnored, { n: f.int(n) }) : t.software.compatOk}</span>
                  </div>
                );
              })}
            </div>
          </div>
        )}
        {full && <PathsTable c={full} />}
        <label className="flex flex-wrap items-center gap-2 text-[13px]">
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
        {other && diff && <DiffView d={diff} />}
        <EditValue keys={Object.keys(full?.kv ?? summary.kv ?? {})} onPlan={(key, value) => requestAction(boardKey, { kind: "set_config_values", config: summary.path, changes: [{ key, value }] })} />
      </div>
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
