// The software page stays still: board snapshots arrive every few seconds, and two with the same meaningful
// data (only the time, the load and the packet counter differ) must not change, reload or remount anything
// on the page. A real change (another config running) still shows.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { act } from "react";
import { createRoot } from "react-dom/client";

import App from "../../src/App";
import { initApi } from "../../src/lib/api";
import { useStore } from "../../src/lib/store";
import type { Snapshot } from "../../src/lib/types";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function settle(ms = 400) {
  await act(async () => {
    await wait(ms);
  });
}

after(async () => {
  for (const k of Object.keys(useStore.getState().boards)) await useStore.getState().disconnect(k);
  setTimeout(() => process.exit(0), 100).unref();
});

/** The same board a few seconds later: the clock, the load and MOHAJER's counter moved, nothing else. */
function later(s: Snapshot, dt: number): Snapshot {
  const n = structuredClone(s);
  n.at_unix += dt;
  n.health = { ...n.health, cpu_pct: (n.health.cpu_pct ?? 10) + dt, max_temp_c: (n.health.max_temp_c ?? 50) + 0.3 };
  if (n.report.identity) n.report.identity = { ...n.report.identity, uptime_s: (n.report.identity.uptime_s ?? 0) + dt, time_unix: (n.report.identity.time_unix ?? 0) + dt };
  if (n.report.runtime) n.report.runtime = { ...n.report.runtime, mohajer_pkts: (n.report.runtime.mohajer_pkts ?? 0) + 100 * dt };
  return n;
}

test("the software page does not move when a snapshot changes nothing that it shows", async () => {
  await initApi();
  useStore.setState({ lang: "en" });
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  await act(async () => root.render(<App />));
  await act(async () => {
    await useStore.getState().connect("demo-vns");
  });
  // the demo board's own snapshots (every 3 s) would be a second writer: this test applies its own
  await (await import("../../src/lib/api")).api.disconnect("demo-vns");
  await act(async () => useStore.getState().go("software"));
  await settle(500);
  // open the running config: its settings form loads once
  const row = [...document.querySelectorAll("[data-config] button")].find((b) => b.textContent?.includes("serial_hil_imx_flight.cfg")) as HTMLButtonElement;
  assert.ok(row, "the config list shows the running config");
  await act(async () => row.click());
  await settle(1200);
  const page = document.querySelector('[data-page="software"]')!;
  const sections = ["now", "configs", "viewer"].map((n) => page.querySelector(`[data-section="${n}"]`));
  assert.ok(sections.every(Boolean), "the three main sections are there");
  const before = sections.map((e) => e!.outerHTML);
  const changes: MutationRecord[] = [];
  const obs = new MutationObserver((m) => changes.push(...m));
  obs.observe(page, { subtree: true, childList: true, characterData: true, attributes: true, attributeOldValue: true, characterDataOldValue: true });

  const key = "demo-vns";
  const snap = useStore.getState().boards[key]!.snapshot!;
  await act(async () => useStore.getState().applySnapshot(key, later(snap, 3)));
  await settle(300);
  await act(async () => useStore.getState().applySnapshot(key, later(snap, 6)));
  await settle(300);
  obs.disconnect();

  const now = ["now", "configs", "viewer"].map((n) => page.querySelector(`[data-section="${n}"]`));
  now.forEach((e, i) => assert.equal(e, sections[i], `section ${i} was remounted`));
  now.forEach((e, i) => assert.equal(e!.outerHTML, before[i], `section ${i} changed`));
  // (React writes an input's name and type again on each render; a write of the same value changes nothing)
  const real = changes.filter((c) =>
    c.type === "attributes" ? c.oldValue !== (c.target as Element).getAttribute(c.attributeName ?? "") : c.type === "characterData" ? c.oldValue !== c.target.textContent : true,
  );
  const names = [...new Set(real.map((c) => `${c.type}:${c.attributeName ?? ""}:${(c.target as Element).tagName ?? "#text"}`))];
  assert.equal(real.length, 0, `the page changed: ${names.join(" | ")}`);

  // a real change still shows: another config is the running one
  const moved = later(snap, 9);
  moved.active = { ...moved.active!, config_name: "other.cfg" };
  await act(async () => useStore.getState().applySnapshot(key, moved));
  await settle(200);
  assert.match(page.querySelector('[data-section="now"]')!.textContent ?? "", /other\.cfg/);
  await act(async () => root.unmount());
});
