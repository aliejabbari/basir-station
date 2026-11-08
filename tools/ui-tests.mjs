// The UI's behaviour tests: each tests/ui/*.test.tsx is bundled with esbuild (from Vite) and run by
// Node's own test runner in a happy-dom window (tests/ui/setup-dom.mjs). No browser, no Tauri.   npm test
import { readdirSync, mkdirSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { spawnSync } from "node:child_process";
import { build } from "esbuild";

const here = resolve(import.meta.dirname, "..");
const dir = join(here, "tests", "ui");
// inside node_modules, so the bundles find happy-dom and React the normal way
const out = join(here, "node_modules", ".cache", "basir-ui-tests");
mkdirSync(out, { recursive: true });
const files = readdirSync(dir).filter((f) => f.endsWith(".test.tsx") || f.endsWith(".test.ts"));
await build({
  entryPoints: files.map((f) => join(dir, f)),
  outdir: out,
  bundle: true,
  platform: "node",
  format: "esm",
  jsx: "automatic",
  outExtension: { ".js": ".mjs" },
  packages: "external",
  logLevel: "warning",
  // style sheets mean nothing here
  plugins: [{ name: "no-css", setup: (b) => {
    b.onResolve({ filter: /\.css$/ }, (a) => ({ path: a.path, namespace: "no-css" }));
    b.onLoad({ filter: /.*/, namespace: "no-css" }, () => ({ contents: "", loader: "js" }));
  } }],
});
const setup = join(dir, "setup-dom.mjs");
const r = spawnSync(process.execPath, ["--import", setup, "--test", ...files.map((f) => join(out, f.replace(/\.tsx?$/, ".mjs")))], { stdio: "inherit" });
rmSync(out, { recursive: true, force: true });
process.exit(r.status ?? 1);
