// The pages this change touched, rendered whole with the demo boards (the browser backend): nothing
// crashes, the build picker is gone, the configs page lists configs with their build as information,
// the recordings page offers "without images" and delete, the scan finds the demo boards, and a
// board's power menu is there.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { act } from "react";
import { createRoot } from "react-dom/client";

import App from "../../src/App";
import { NetworkBanner, onBoardNet } from "../../src/components/Shell";
import { makeI18n } from "../../src/i18n";
import { api, initApi } from "../../src/lib/api";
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

test("the autopilot rows of the readiness list follow the protocol", () => {
  for (const lang of ["fa", "en"] as const) {
    const i = makeI18n(lang, false);
    const poori = { protocol: "poori" };
    assert.notEqual(i.checkTitle("uart", poori), i.checkTitle("uart", { protocol: "mohajer" }));
    assert.notEqual(i.checkTitle("mohajer", poori), i.checkTitle("mohajer"));
    assert.equal(i.checkTitle("service", poori), i.checkTitle("service"), "other rows keep their name");
  }
  const en = makeI18n("en", false);
  assert.equal(en.checkTitle("uart", { protocol: "poori" }), "Poori port");
  assert.equal(en.checkTitle("mohajer", { protocol: "poori" }), "Poori packets");
  assert.match(en.checkText({ id: "mohajer", state: "ok", params: { packets: 250, protocol: "poori" } }), /^Poori is sending: 250/);
  assert.match(en.checkText({ id: "mohajer", state: "ok", params: { packets: 250, protocol: "mohajer" } }), /^MOHAJER is sending/);
});

test("the boards' subnet test counts wired links only", () => {
  const wifi = { name: "wlo1", addrs: ["10.0.0.50/24"], wired: false, why_not: "wireless" };
  assert.equal(onBoardNet({ links: [{ iface: "enp0s31f6", addr: "10.0.0.1", prefix: 24 }], ifaces: [] }), true);
  // a Wi-Fi network that is itself 10.0.0.x is no link (the core leaves it out of `links`)
  assert.equal(onBoardNet({ links: [], ifaces: [wifi] }), false);
});

test("without a wired port on 10.0.0.x the banner says so and names what is not used", async () => {
  await initApi();
  useStore.setState({ lang: "en" });
  const real = api.boardNet;
  (api as { boardNet: typeof api.boardNet }).boardNet = async () => ({
    links: [],
    ifaces: [
      { name: "docker0", addrs: ["172.17.0.1/16"], wired: false, why_not: "virtual" },
      { name: "enp0s31f6", addrs: [], wired: true, why_not: null },
      { name: "wlo1", addrs: ["192.168.100.20/24"], wired: false, why_not: "wireless" },
    ],
  });
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  await act(async () => root.render(<NetworkBanner />));
  await settle(200);
  assert.match(el.textContent ?? "", /No wired Ethernet port of this computer is on the BASIR boards' network/);
  assert.match(el.textContent ?? "", /wired Ethernet port cabled to the board/);
  assert.match(el.textContent ?? "", /enp0s31f6 no IPv4 address/);
  assert.match(el.textContent ?? "", /wlo1 \(Wi-Fi\)/);
  await act(async () => root.unmount());
  (api as { boardNet: typeof api.boardNet }).boardNet = real;
});

test("pages render with the demo boards", async () => {
  await initApi();
  useStore.setState({ lang: "en" });
  const el = document.createElement("div");
  document.body.appendChild(el);
  const root = createRoot(el);
  await act(async () => root.render(<App />));
  await settle(2500);
  // no board yet: the search by itself (10.0.0.x through the wired port) finds what no saved board is
  assert.match(text(), /Found on 10\.0\.0\.x/);
  assert.match(text(), /10\.0\.0\.7/);
  assert.match(text(), /SSH device/, "an unknown SSH server is a device, not a Jetson");
  assert.doesNotMatch(text(), /Probably a Jetson|probably/i);
  // vns and vns-03 are both saved on 10.0.0.3: the host key there is vns's
  const card = (name: string) => [...document.querySelectorAll("[data-presence]")].find((e) => e.closest(".rounded-xl")?.querySelector("span.truncate")?.textContent === name);
  assert.equal(card("vns-03")?.getAttribute("data-presence"), "other_board");
  assert.match(card("vns-03")?.textContent ?? "", /Not here: another board \(vns\) is at this address/);
  assert.equal(card("vns")?.getAttribute("data-presence"), "here");

  await act(async () => {
    await useStore.getState().connect("demo-vns");
  });
  await settle(300);
  assert.ok(document.querySelector('[aria-label="Shut down or restart the Jetson"]'), "the power menu is in the top bar");

  await act(async () => useStore.getState().go("software"));
  await settle(600);
  assert.doesNotMatch(text(), /This page hit an error|Run this one/);
  assert.match(text(), /serial_hil_imx_flight\.cfg/);
  assert.match(text(), /The service runs it/, "whether the service runs the build");
  // the board's two configs as two cards, the running one marked; the rest behind "Advanced"
  const flightCard = document.querySelector('[data-role="flight"]');
  assert.ok(flightCard && /serial_hil_imx_flight\.cfg/.test(flightCard.textContent ?? "") && /Running/.test(flightCard.textContent ?? ""), "the running flight config is marked");
  assert.match(document.querySelector('[data-role="serial_hil"]')?.textContent ?? "", /serial_hil_dataset\.cfg.*In step with flight/s, "the serial HIL config and its sync state");
  assert.ok(document.querySelector('[data-section="tidy"]'), "more than two configs: the clean-up is proposed");
  assert.equal(document.querySelectorAll('input[type="checkbox"][aria-label^="Select to set aside"]').length, 0, "the other configs wait behind Advanced");
  await act(async () => ([...document.querySelectorAll("button")].find((b) => b.textContent === "Advanced") as HTMLButtonElement).click());
  await settle(200);
  assert.ok(document.querySelectorAll('input[type="checkbox"][aria-label^="Select to set aside"]').length > 0, "other configs can be picked to set aside");

  // a config's settings: the autopilot port is shown, fixed, not offered as a choice
  const row = [...document.querySelectorAll("button")].find((b) => b.textContent?.includes("serial_hil_imx_flight.cfg"));
  assert.ok(row);
  await act(async () => (row as HTMLButtonElement).click());
  await settle(800);
  assert.match(text(), /Fixed UART/);
  assert.match(text(), /\/dev\/ttyTHS1/);

  // the power menu: a plan that says BASIR stops first
  await act(async () => (document.querySelector('[aria-label="Shut down or restart the Jetson"]') as HTMLButtonElement).click());
  const reboot = [...document.querySelectorAll("button")].find((b) => b.textContent === "Restart the Jetson");
  assert.ok(reboot, "restart in the menu");
  await act(async () => (reboot as HTMLButtonElement).click());
  await settle(700);
  assert.match(text(), /BASIR stops first/);
  // running it says which step the board is on: stopping BASIR, then the restart
  const runBtn = [...document.querySelectorAll('[role="dialog"] button')].find((b) => b.textContent === "Run") as HTMLButtonElement;
  await act(async () => runBtn.click());
  await settle(150);
  assert.match(document.querySelector("[data-progress]")?.textContent ?? "", /Step 1 of 2: Stop BASIR/);
  await settle(450);
  assert.match(document.querySelector("[data-progress]")?.textContent ?? "", /Step 2 of 2: Restart the board/);
  await settle(900);
  assert.equal(useStore.getState().actionRequest, null, "the plan closed when it was done");
  assert.match(text(), /The Jetson is restarting; Station reconnects by itself/);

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
