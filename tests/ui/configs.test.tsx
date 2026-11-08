// The board's two configs on the Software page, with the demo boards: the flight and serial HIL cards, the
// compact settings form (every group there, each remembered open or closed, nothing moving while a change is
// checked), a change planned into both configs, the text searched, the clean-up and the archive brought back.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { act } from "react";
import { createRoot } from "react-dom/client";

import App from "../../src/App";
import { initApi } from "../../src/lib/api";
import { useStore } from "../../src/lib/store";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function settle(ms = 400) {
  await act(async () => {
    await wait(ms);
  });
}
const text = () => document.body.textContent ?? "";
const button = (re: RegExp, within: ParentNode = document) => [...within.querySelectorAll("button")].find((b) => re.test(b.textContent ?? "")) as HTMLButtonElement | undefined;
async function click(b: HTMLElement | null | undefined) {
  assert.ok(b, "the button is there");
  await act(async () => b!.click());
}
/** React's input value setter, then the event it listens for. */
async function type(el: HTMLInputElement, v: string) {
  await act(async () => {
    const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "value")!.set!;
    set.call(el, v);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

after(async () => {
  for (const k of Object.keys(useStore.getState().boards)) await useStore.getState().disconnect(k);
  setTimeout(() => process.exit(0), 100).unref();
});

async function softwarePage() {
  await initApi();
  try {
    localStorage.removeItem("basir.settings.open");
  } catch {
    /* none */
  }
  useStore.setState({ lang: "en" });
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  await act(async () => root.render(<App />));
  await act(async () => {
    await useStore.getState().connect("demo-vns");
  });
  // the demo's own snapshots every 3 s would be a second writer
  await (await import("../../src/lib/api")).api.disconnect("demo-vns");
  await act(async () => useStore.getState().go("software"));
  await settle(500);
  return root;
}

test("the settings form renders every group, remembers which are open, and nothing moves while a change is checked", async () => {
  const root = await softwarePage();
  const flight = document.querySelector('[data-role="flight"]')!;
  await click(button(/^Settings$/, flight));
  await settle(1200);
  const form = document.querySelector('[data-section="settings-form"]')!;
  assert.ok(form, "the form is there");
  const ids = () => [...form.querySelectorAll("[data-group]")].map((g) => g.getAttribute("data-group"));
  assert.deepEqual(ids(), ["link", "camera", "map", "matching", "recording"], "every group, in order");
  // the default: link, camera and map open; matching and recording closed; open them
  const open = () => [...form.querySelectorAll("[data-group]")].filter((g) => g.querySelector("[data-setting]")).map((g) => g.getAttribute("data-group"));
  assert.deepEqual(open(), ["link", "camera", "map"]);
  for (const id of ["matching", "recording"]) await click(form.querySelector(`[data-group="${id}"] > button`) as HTMLButtonElement);
  await settle(100);
  assert.deepEqual(open(), ["link", "camera", "map", "matching", "recording"]);
  // one row per setting, the fixed UART inline, the calibration in the camera group
  assert.ok(form.querySelectorAll("[data-setting]").length >= 25, `${form.querySelectorAll("[data-setting]").length} rows`);
  assert.match(form.querySelector('[data-setting="streamer.port"]')?.textContent ?? "", /\/dev\/ttyTHS1.*Fixed UART/);
  assert.ok(form.querySelector('[data-group="camera"] [data-setting="calibration"]'), "the calibration row");
  assert.equal(form.querySelector('[data-section="pending"]'), null, "no bar without a change");

  // a change: the groups and rows stay the very same nodes while the core re-checks it
  const groups = [...form.querySelectorAll("[data-group]")];
  const rows = groups.map((g) => g.querySelectorAll("[data-setting]").length);
  const input = form.querySelector('[data-setting="hil_serial.tx_rate_hz"] input') as HTMLInputElement;
  await type(input, "20");
  await settle(900);
  assert.deepEqual([...form.querySelectorAll("[data-group]")], groups, "no group was remounted");
  assert.deepEqual(groups.map((g) => g.querySelectorAll("[data-setting]").length), rows, "no row came or went");
  const bar = form.querySelector('[data-section="pending"]');
  assert.match(bar?.textContent ?? "", /1 changes.*also written to serial_hil_dataset\.cfg/s, "one slim bar: the change, and where else it goes");
  assert.match(form.querySelector('[data-group="link"] > button')?.textContent ?? "", /1 changes/, "the group says it holds a change");

  // review and write: one plan with both configs
  await click(button(/^Review & write$/, bar!));
  await settle(700);
  const dlg = document.querySelector('[role="dialog"]')!;
  assert.match(dlg.textContent ?? "", /config\/serial_hil_imx_flight\.cfg.*config\/serial_hil_dataset\.cfg/s, "both configs are edited");
  assert.match(dlg.textContent ?? "", /The same keys go into serial_hil_dataset\.cfg too: hil_serial\.tx_rate_hz/);
  await click(button(/^Cancel$/, dlg));
  await settle(100);
  await click(button(/^Discard$/, form));
  await settle(100);
  assert.equal(form.querySelector('[data-section="pending"]'), null);

  // a group closed stays closed when the form comes back
  await click(form.querySelector('[data-group="matching"] > button') as HTMLButtonElement);
  await settle(50);
  await click(button(/^Settings$/, flight));
  await settle(100);
  assert.equal(document.querySelector('[data-section="settings-form"]'), null, "the form is closed");
  await click(button(/^Settings$/, flight));
  await settle(1200);
  const again = document.querySelector('[data-section="settings-form"]')!;
  const openNow = [...again.querySelectorAll("[data-group]")].filter((g) => g.querySelector("[data-setting]")).map((g) => g.getAttribute("data-group"));
  assert.deepEqual(openNow, ["link", "camera", "map", "recording"], "as it was left");

  // the text: the window's height, line numbers, a search that counts and steps
  await click(button(/^Text$/, document.querySelector('[data-section="viewer"]')!));
  await settle(800);
  const search = document.querySelector('[data-section="viewer"] input') as HTMLInputElement;
  await type(search, "lens_c");
  await settle(200);
  assert.match(document.querySelector('[data-section="viewer"]')?.textContent ?? "", /1 of 2/);
  assert.equal(document.querySelectorAll('[data-section="config-text"] mark').length, 2);
  await act(async () => search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })));
  await settle(100);
  assert.match(document.querySelector('[data-section="viewer"]')?.textContent ?? "", /2 of 2/);
  await act(async () => root.unmount());
});

test("the clean-up sets the rest aside in one grouped plan, and the archive brings it back", async () => {
  const root = await softwarePage();
  const tidy = document.querySelector('[data-section="tidy"]')!;
  assert.match(tidy.textContent ?? "", /\d+ more in the config folders/);
  await click(button(/^Set aside$/, tidy));
  await settle(700);
  const dlg = document.querySelector('[role="dialog"]')!;
  // a hundred moves are two items, one per build, their names a click away
  assert.equal(dlg.querySelectorAll("ol > li").length, 2, dlg.textContent ?? "");
  assert.match(dlg.textContent ?? "", /Set 54 aside in ~\/Desktop\/moj\/\.config_archive\/Basir_HIL_06314e5_/);
  assert.match(dlg.textContent ?? "", /not deleted but set aside/);
  await click(button(/^Run$/, dlg));
  await settle(1600);
  assert.equal(document.querySelector('[data-section="tidy"]'), null, "nothing left to set aside");
  await click(button(/^Advanced$/));
  await settle(200);
  const archives = document.querySelector('[data-section="archives"]')!;
  assert.equal(archives.querySelectorAll("li").length, 2, "one archive per build");
  await click(button(/^Bring back$/, archives));
  await settle(700);
  const back = document.querySelector('[role="dialog"]')!;
  assert.match(back.textContent ?? "", /Bring 54 back into/);
  await click(button(/^Run$/, back));
  await settle(1600);
  assert.ok(document.querySelector('[data-section="tidy"]'), "the configs are back: the clean-up is proposed again");
  assert.equal(document.querySelectorAll('[data-section="archives"] li').length, 1);
  await act(async () => root.unmount());
});

test("the serial HIL card: in step, re-made from the flight config on another recording", async () => {
  const root = await softwarePage();
  const hil = document.querySelector('[data-role="serial_hil"]')!;
  assert.match(hil.textContent ?? "", /serial_hil_dataset\.cfg/);
  assert.match(hil.textContent ?? "", /In step with flight/);
  await click(button(/^Change the recording$/, hil));
  await settle(900);
  const dlg = document.querySelector('[role="dialog"]')!;
  assert.match(dlg.textContent ?? "", /Made from serial_hil_imx_flight\.cfg/);
  await click(button(/^Check on the board$/, dlg));
  await settle(800);
  const check = dlg.querySelector('[data-section="hil-check"]');
  assert.ok(check, "the board's answer");
  assert.equal(check!.querySelectorAll(".text-crit").length, 0, check!.textContent ?? "");
  await click(button(/^Plan$/, dlg));
  await settle(900);
  const plan = [...document.querySelectorAll('[role="dialog"]')].pop()!;
  assert.match(plan.textContent ?? "", /Make the serial HIL config from the flight config|Re-sync/);
  assert.match(plan.textContent ?? "", /serial_hil_dataset\.cfg/);
  await act(async () => root.unmount());
});
