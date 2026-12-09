// BASIR Station HIL's page holds the field page and nothing else of the station: the field-mode Vite build is made
// here (into dist-test/field-bundle) with a list of every source module that went into it, and checked:
//  - every module from src/ is the field page's own (src/field/) or one of the few shared ones it needs;
//  - no page, dialog, store, backend or dictionary of the full BASIR Station is in it;
//  - the JavaScript names the field edition's eight commands and none of the full edition's.
//   npm run test:field-bundle
import assert from "node:assert/strict";
import { readFileSync, readdirSync, rmSync } from "node:fs";
import { join, relative, resolve } from "node:path";
import { build } from "vite";

const here = resolve(import.meta.dirname, "..");
const out = join(here, "dist-test", "field-bundle");
const modules = new Set();

await build({
  root: here,
  configFile: join(here, "vite.config.ts"),
  mode: "field",
  logLevel: "warn",
  build: { outDir: out, emptyOutDir: true },
  plugins: [
    {
      name: "list-modules",
      generateBundle(_opts, bundle) {
        for (const chunk of Object.values(bundle)) if (chunk.type === "chunk") for (const id of chunk.moduleIds) modules.add(id);
      },
    },
  ],
});

const fromSrc = [...modules].filter((id) => !id.includes("node_modules") && !id.startsWith("\0")).map((id) => relative(here, id.split("?")[0]).replaceAll("\\", "/")).filter((p) => p.startsWith("src/"));
const shared = new Set(["src/components/primitives.tsx", "src/components/NetBanner.tsx", "src/i18n/net.ts", "src/lib/format.ts", "src/styles.css"]);
const strange = fromSrc.filter((p) => !p.startsWith("src/field/") && !shared.has(p));
assert.deepEqual(strange, [], `modules of the full station in the field bundle: ${strange.join(", ")}`);
for (const p of ["src/field/main.tsx", "src/field/FieldApp.tsx", "src/field/api.ts", "src/components/NetBanner.tsx"]) assert.ok(fromSrc.includes(p), `${p} is missing from the field bundle`);
for (const p of ["src/App.tsx", "src/main.tsx", "src/lib/api.ts", "src/lib/store.ts", "src/lib/demoBackend.ts", "src/i18n/fa.ts", "src/i18n/en.ts", "src/components/ui.tsx", "src/components/Shell.tsx"]) {
  assert.ok(!fromSrc.includes(p), `${p} is in the field bundle`);
}
const pages = readdirSync(join(here, "src", "pages")).map((f) => `src/pages/${f}`);
assert.ok(pages.length >= 6 && pages.every((p) => !fromSrc.includes(p)), "a page of the full station is in the field bundle");

// the commands it can call
const js = readdirSync(join(out, "assets")).filter((f) => f.endsWith(".js")).map((f) => readFileSync(join(out, "assets", f), "utf8")).join("\n");
const field = ["field_info", "field_net", "field_search", "field_connect", "field_state", "field_refresh", "field_switch", "field_frame", "field_disconnect", "field_serial_ports", "field_serial_start", "field_serial_status", "field_serial_stop"];
for (const c of field) assert.ok(js.includes(`"${c}"`), `the field page does not call ${c}`);
const full = [];
for (const f of ["src-tauri/src/full.rs", "src-tauri/src/full/provision_cmds.rs"]) {
  const lines = readFileSync(join(here, f), "utf8").split("\n").map((l) => l.trim());
  lines.forEach((l, i) => {
    if (l !== "#[tauri::command]") return;
    const next = lines.slice(i + 1).find((x) => !x.startsWith("#["));
    const m = next?.match(/^(?:pub\s+)?(?:async\s+)?fn\s+([a-z0-9_]+)/);
    if (m) full.push(m[1]);
  });
}
assert.ok(full.length > 80 && full.includes("run_action"), `the full edition's commands were not read (${full.length})`);
const called = full.filter((c) => js.includes(`"${c}"`) || js.includes(`'${c}'`) || js.includes(`\`${c}\``));
assert.deepEqual(called, [], `the field page names commands of the full station: ${called.join(", ")}`);
for (const p of ["plugin:dialog", "plugin:opener", "plugin:window-state", "tiles://", "camera://", "basemap://"]) assert.ok(!js.includes(p), `the field page names ${p}`);
const html = readFileSync(join(out, "index.html"), "utf8");
assert.ok(html.includes("<title>بصیر استیشن HIL</title>") && (html.match(/<script /g) ?? []).length === 1, "the page's HTML");

rmSync(out, { recursive: true, force: true });
console.log(`field bundle: ${fromSrc.length} source modules, all the field page's own; ${field.length} commands; none of the full station's ${full.length}`);
