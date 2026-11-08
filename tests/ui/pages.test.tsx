// The pages this change touched, rendered whole with the demo boards (the browser backend): nothing
// crashes, the build picker is gone, the configs page lists configs with their build as information,
// the recordings page offers "without images" and delete, the scan finds the demo boards, and a
// board's power menu is there.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { act } from "react";
import { createRoot } from "react-dom/client";

import App from "../../src/App";
import { onBoardNet } from "../../src/components/Shell";
import { initApi } from "../../src/lib/api";
import { useStore } from "../../src/lib/store";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function settle(ms = 400) {
  await act(async () => {
    await wait(ms);
  });
}
const text = () => document.body.textContent ?? "";

after(async () => {
  for (const k of Object.keys(useStore.getState().boards)) await useStore.getState().disconnect(k);
  // the demo's toasts and timers would keep the test process alive
  setTimeout(() => process.exit(0), 100).unref();
});

test("the boards' subnet test", () => {
  assert.equal(onBoardNet([{ iface: "eth0", addr: "10.0.0.1", prefix: 24 }]), true);
  assert.equal(onBoardNet([{ iface: "wlan0", addr: "192.168.1.5", prefix: 24 }, { iface: "eth1", addr: "10.0.1.5", prefix: 24 }]), false);
  assert.equal(onBoardNet([]), false);
});

test("pages render with the demo boards", async () => {
  await initApi();
  useStore.setState({ lang: "en" });
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  await act(async () => root.render(<App />));
  await settle(2500);
  // no board yet: the search by itself finds the board the station does not know
  assert.match(text(), /Boards found on the network/);
  assert.match(text(), /10\.0\.0\.7/);

  await act(async () => {
    await useStore.getState().connect("demo-vns");
  });
  await settle(300);
  assert.ok(document.querySelector('[aria-label="Shut down or restart the Jetson"]'), "the power menu is in the top bar");

  await act(async () => useStore.getState().go("software"));
  await settle(600);
  assert.doesNotMatch(text(), /This page hit an error|Run this one/);
  assert.match(text(), /serial_hil_imx_flight\.cfg/);
  assert.match(text(), /basir-hil service/, "the running config is marked");
  assert.ok(document.querySelectorAll('input[type="checkbox"][aria-label^="Select to delete"]').length > 0, "configs can be picked for deletion");

  // a config's settings: the autopilot port is shown, fixed, not offered as a choice
  const row = [...document.querySelectorAll("button")].find((b) => b.textContent?.includes("serial_hil_imx_flight.cfg"));
  assert.ok(row);
  await act(async () => (row as HTMLButtonElement).click());
  await settle(800);
  assert.match(text(), /Fixed: 40-pin header UART/);
  assert.match(text(), /\/dev\/ttyTHS1/);

  // the power menu: a plan that says BASIR stops first
  await act(async () => (document.querySelector('[aria-label="Shut down or restart the Jetson"]') as HTMLButtonElement).click());
  const reboot = [...document.querySelectorAll("button")].find((b) => b.textContent === "Restart the Jetson");
  assert.ok(reboot, "restart in the menu");
  await act(async () => (reboot as HTMLButtonElement).click());
  await settle(700);
  assert.match(text(), /BASIR stops first/);
  await act(async () => useStore.getState().closeAction());

  await act(async () => useStore.getState().go("recordings"));
  await settle(2500);
  assert.doesNotMatch(text(), /This page hit an error/);
  assert.match(text(), /Select recordings without images \(\d+\)/);
  assert.match(text(), /No images|With images/);
  // select those without images, delete: the plan lists them with the total and says it is for good
  const bare = [...document.querySelectorAll("button")].find((b) => /Select recordings without images/.test(b.textContent ?? ""));
  await act(async () => (bare as HTMLButtonElement).click());
  await settle(200);
  const del = [...document.querySelectorAll("button")].find((b) => /^Delete \d+ recordings$/.test(b.textContent ?? ""));
  assert.ok(del && !(del as HTMLButtonElement).disabled, "delete is offered for the selection");
  await act(async () => (del as HTMLButtonElement).click());
  await settle(900);
  assert.match(text(), /deleted for good\. This cannot be undone/);

  await act(async () => root.unmount());
});
