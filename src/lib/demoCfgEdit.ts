// The demo backend's stand-in for the core's config edit (cfg::set_value and actions::line_diff), so a
// demo board can show the plan of a settings change. Only the browser preview loads it; on a real board
// the Rust core plans every change.

import type { DiffLine } from "./types";

/** Set `section.key = value`, keeping the layout: the last assignment changes, a missing key goes after
 * the last key of its section, a missing section at the end of the file. */
export function setValue(text: string, section: string, key: string, value: string): string {
  const lines = text.match(/[^\n]*\n|[^\n]+$/g) ?? [];
  let cur = "";
  let hit = -1;
  let last = -1;
  lines.forEach((raw, i) => {
    const line = raw.trim();
    if (line.startsWith("[") && line.endsWith("]") && line.length >= 2) {
      cur = line.slice(1, -1).trim();
      if (cur === section) last = i;
      return;
    }
    if (!line || line.startsWith("#") || line.startsWith(";")) return;
    const eq = line.indexOf("=");
    if (eq >= 0 && cur === section) {
      last = i;
      if (line.slice(0, eq).trim() === key) hit = i;
    }
  });
  const pad = (k: string) => k.padEnd(Math.max(17, k.length));
  if (hit >= 0) {
    const raw = lines[hit];
    const ending = raw.endsWith("\n") ? "\n" : "";
    const body = raw.replace(/\r?\n$/, "");
    const eq = body.indexOf("=");
    const after = body.slice(eq + 1);
    const lead = after.slice(0, after.length - after.trimStart().length) || " ";
    const rest = after.trimStart();
    const c = rest.search(/[#;]/);
    let tail = "";
    if (c >= 0) {
      const before = rest.slice(0, c);
      const gap = before.slice(before.trimEnd().length) || " ";
      tail = gap + rest.slice(c);
    }
    lines[hit] = `${body.slice(0, eq)}=${lead}${value}${tail}${ending}`;
    return lines.join("");
  }
  if (last >= 0) {
    if (!lines[last].endsWith("\n")) lines[last] += "\n";
    lines.splice(last + 1, 0, `${pad(key)} = ${value}\n`);
    return lines.join("");
  }
  let s = lines.join("");
  if (s && !s.endsWith("\n")) s += "\n";
  return `${s}\n[${section}]\n${pad(key)} = ${value}\n`;
}

/** Line diff with `ctx` lines of context around each change; long unchanged runs collapse to `~`. */
export function lineDiff(a: string, b: string, ctx = 2): DiffLine[] {
  const al = a.split("\n");
  const bl = b.split("\n");
  if (al[al.length - 1] === "") al.pop();
  if (bl[bl.length - 1] === "") bl.pop();
  let pre = 0;
  while (pre < al.length && pre < bl.length && al[pre] === bl[pre]) pre++;
  let suf = 0;
  while (suf < al.length - pre && suf < bl.length - pre && al[al.length - 1 - suf] === bl[bl.length - 1 - suf]) suf++;
  const am = al.slice(pre, al.length - suf);
  const bm = bl.slice(pre, bl.length - suf);
  const n = am.length;
  const m = bm.length;
  const dp = Array.from({ length: n + 1 }, () => new Array<number>(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--) dp[i][j] = am[i] === bm[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
  const full: DiffLine[] = al.slice(0, pre).map((t, k) => ({ op: " ", old: k + 1, new: k + 1, text: t }));
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && am[i] === bm[j]) {
      full.push({ op: " ", old: pre + i + 1, new: pre + j + 1, text: am[i] });
      i++;
      j++;
    } else if (i < n && (j === m || dp[i + 1][j] >= dp[i][j + 1])) {
      full.push({ op: "-", old: pre + i + 1, new: null, text: am[i] });
      i++;
    } else {
      full.push({ op: "+", old: null, new: pre + j + 1, text: bm[j] });
      j++;
    }
  }
  for (let k = 0; k < suf; k++) {
    const oi = al.length - suf + k;
    const ni = bl.length - suf + k;
    full.push({ op: " ", old: oi + 1, new: ni + 1, text: al[oi] });
  }
  const changed = full.flatMap((d, k) => (d.op !== " " ? [k] : []));
  const keep = (k: number) => changed.some((c) => k + ctx >= c && k <= c + ctx);
  const out: DiffLine[] = [];
  let skipping = false;
  full.forEach((d, k) => {
    if (d.op !== " " || keep(k)) {
      out.push(d);
      skipping = false;
    } else if (!skipping) {
      out.push({ op: "~", old: null, new: null, text: "" });
      skipping = true;
    }
  });
  return out;
}

/** The sections of a config text. */
export function sectionsOf(text: string): Set<string> {
  const out = new Set<string>();
  for (const raw of text.split("\n")) {
    const l = raw.trim();
    if (l.startsWith("[") && l.endsWith("]") && l.length >= 2) out.add(l.slice(1, -1).trim());
  }
  return out;
}
