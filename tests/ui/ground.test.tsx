// The ground-control page with the demo board (a recorded Poori board run, played by the browser
// backend): it renders, its map and instruments are made once and updated in place, a gesture lets
// go of the aircraft, the trails stay bounded however long the views come, and the follow rules hold.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { act } from "react";
import { createRoot } from "react-dom/client";

import App from "../../src/App";
import { ageText, fx } from "../../src/components/ground/Hud";
import { lerpPose } from "../../src/components/ground/overlay";
import { initApi } from "../../src/lib/api";
import { afterUserGesture, angleDelta, easeAngle, mapRotation, mercX, mercY, stepTurn, takeTrail, Trail, TRAIL_CAPS, trailsFor } from "../../src/lib/ground";
import { useStore } from "../../src/lib/store";
import type { GroundView, LiveView, TrailPt } from "../../src/lib/types";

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

test("follow: any gesture lets go, heading-up turns only a followed map, the short way round", () => {
  assert.deepEqual(afterUserGesture({ on: true, headingUp: true }), { on: false, headingUp: true }, "heading-up stays the user's choice");
  assert.deepEqual(afterUserGesture({ on: false, headingUp: false }), { on: false, headingUp: false });
  assert.equal(mapRotation({ on: true, headingUp: true }, 270), -270);
  assert.equal(mapRotation({ on: false, headingUp: true }, 270), 0, "not following: north up");
  assert.equal(mapRotation({ on: true, headingUp: false }, 270), 0);
  assert.equal(mapRotation({ on: true, headingUp: true }, null), 0, "no heading: north up");
  assert.equal(angleDelta(350, 10), 20);
  assert.equal(angleDelta(10, 350), -20);
  assert.equal(angleDelta(0, 180), 180);
  // easing from 350 to 10 goes through 0, never through 180
  let a = 350;
  for (let i = 0; i < 40; i++) {
    a = easeAngle(a, 10, 1 / 60);
    const norm = ((a % 360) + 360) % 360;
    assert.ok(norm >= 349.9 || norm <= 10.1, `went the long way: ${norm}`);
  }
  // the map turns back to exactly north (no rotate(0.04deg) left over), and stops changing
  let r = -106;
  let frames = 0;
  while (r !== 0 && frames < 600) {
    r = stepTurn(r, 0, 1 / 60);
    frames++;
  }
  assert.equal(r, 0, `still turned after ${frames} frames`);
  assert.ok(frames < 200, `${frames} frames`);
  assert.equal(stepTurn(0, 0, 1 / 60), 0);
  // heading 270: the map turns to +90 (= -270) the short way and then holds still
  r = 10;
  for (let i = 0; i < 400; i++) {
    const next = stepTurn(r, mapRotation({ on: true, headingUp: true }, 270), 1 / 60);
    assert.ok(Math.abs(angleDelta(r, next)) < 10, `a jump: ${r} -> ${next}`);
    r = next;
  }
  assert.equal(r, 90);
  assert.equal(stepTurn(r, -270, 1 / 60), r, "there: unchanged, so nothing is redrawn for it");
  // 170 -> -170 goes through 180, not through 0
  r = 170;
  for (let i = 0; i < 60; i++) {
    r = stepTurn(r, -170, 1 / 60);
    assert.ok(Math.abs(r) >= 169.9, `went the long way: ${r}`);
  }
  // the pose eases the same way: yaw 359 -> 1 passes 0
  const p = lerpPose({ pos: [33, 51], yaw: 359, footprint: null, axis: null }, { pos: [33.001, 51.001], yaw: 1, footprint: null, axis: null }, 0.5);
  assert.ok(Math.abs(((p.yaw ?? 0) + 360) % 360) < 1e-9 || Math.abs((p.yaw ?? 0) - 360) < 1e-9, `${p.yaw}`);
  assert.deepEqual(p.pos, [33.0005, 51.0005]);
});

test("trails are bounded and start again on a reset", () => {
  const t = new Trail(100);
  for (let i = 0; i < 1000; i++) t.push(i, 33 + i * 1e-5, 51);
  assert.ok(t.n <= 100 && t.n > 50, `${t.n}`);
  assert.equal(t.t[t.n - 1], 999, "the newest stays");
  assert.equal(t.brk[0], 1, "the cut start is no line from nowhere");
  assert.ok(Math.abs(t.x[0] - mercX(51)) < 1e-12 && Math.abs(t.y[t.n - 1] - mercY(33 + 999e-5)) < 1e-12);
  t.push(1, NaN, 51);
  assert.equal(t.t[t.n - 1], 999, "no NaN points");
  const v = (pts: TrailPt[], reset: boolean) => ({ ground: { trail: pts, reset } as unknown as GroundView }) as LiveView;
  takeTrail("k", v([[0, 1, 33, 51], [1, 1, 33, 51], [2, 1, 33, 51], [3, 1, 33, 51]], false));
  const tr = trailsFor("k");
  assert.deepEqual([tr.input.n, tr.match.n, tr.sent.n, tr.classical.n], [1, 1, 1, 1]);
  takeTrail("k", v([[4, 2, 0, 0], [0, 2, 33.1, 51.1]], false));
  assert.equal(tr.input.brk[1], 1, "a break starts the input line again");
  takeTrail("k", v([[0, 3, 33, 51]], true));
  assert.equal(tr.size, 1, "a reset view clears what was there");
});

test("instruments format with fixed widths and Latin digits", () => {
  assert.equal(fx(812.4), "812");
  assert.equal(fx(54.06, 1), "54.1");
  assert.equal(fx(null), "—");
  assert.equal(fx(NaN), "—");
  assert.equal(ageText(0.42), "0.4 s");
  assert.equal(ageText(12.4), "12 s");
  assert.equal(ageText(185), "3 min");
  assert.equal(ageText(null), "—");
});

test("the page renders, updates in place, lets go on a gesture, and stays bounded", async () => {
  await initApi();
  useStore.setState({ lang: "en" });
  const el = document.createElement("div");
  el.style.width = "1300px";
  el.style.height = "800px";
  document.body.appendChild(el);
  const root = createRoot(el);
  await act(async () => root.render(<App />));
  await settle(300);
  // without a board the page still opens: it offers a replay
  await act(async () => useStore.getState().go("live"));
  await settle(300);
  assert.ok(document.querySelector("[data-no-board]"), "no board: the page says what it can do");
  assert.match(document.body.textContent ?? "", /No board connected/);

  await act(async () => {
    await useStore.getState().connect("demo-vns");
  });
  await act(async () => useStore.getState().go("live"));
  await settle(2500);
  const text = () => document.body.textContent ?? "";
  assert.doesNotMatch(text(), /This page hit an error/);
  const hud = document.querySelector("[data-hud]");
  const map = document.querySelector(".leaflet-container");
  const canvas = document.querySelector("[data-ground-page] canvas");
  assert.ok(hud && map && canvas, "instruments, map and drawing are there");
  assert.equal(document.querySelector("[data-state]")?.getAttribute("data-state"), "tracking");
  assert.match(text(), /Height above ground/);
  assert.match(text(), /Poori/);
  assert.match(text(), /rebuilt/, "this build logs no Poori TX: the fix is marked rebuilt");
  const valueNodes = [...hud!.querySelectorAll("[data-value]")];
  const before = valueNodes.map((n) => n.textContent);
  const seq0 = Object.values(useStore.getState().live)[0]?.view?.ground?.seq ?? 0;
  await settle(1500);
  const seq1 = Object.values(useStore.getState().live)[0]?.view?.ground?.seq ?? 0;
  assert.ok(seq1 > seq0 + 5, `views keep coming (${seq0} -> ${seq1})`);
  assert.equal(document.querySelector("[data-hud]"), hud, "the instruments are not remounted");
  assert.equal(document.querySelector(".leaflet-container"), map, "nor the map");
  assert.equal(document.querySelector("[data-ground-page] canvas"), canvas, "nor the canvas");
  const after1 = [...hud!.querySelectorAll("[data-value]")];
  assert.equal(after1.length, valueNodes.length, "the same rows");
  assert.ok(after1.every((n, i) => n === valueNodes[i]), "value nodes kept, text replaced");
  assert.notDeepEqual(after1.map((n) => n.textContent), before, "and the numbers moved");

  // a wheel turn over the map is a zoom by the user: follow lets go
  const follow = document.querySelector("[data-follow]") as HTMLButtonElement;
  assert.equal(follow.getAttribute("aria-pressed"), "true");
  const rotor = (map as HTMLElement).parentElement!;
  await act(async () => {
    rotor.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: -120, clientX: 600, clientY: 400 }));
  });
  await settle(100);
  assert.equal(follow.getAttribute("aria-pressed"), "false", "a zoom by the user lets go of the aircraft");
  await act(async () => follow.click());
  await settle(100);
  assert.equal(follow.getAttribute("aria-pressed"), "true", "one button follows again");

  // a long session at 20 Hz: the trails stay within their caps, the store and the page do not grow
  const key = "demo-vns";
  const nodes0 = document.getElementsByTagName("*").length;
  const base = useStore.getState().live[key]!.view!;
  let t = 0;
  for (let i = 0; i < 20 * 60 * 10; i++) {
    t += 0.05;
    const lat = 33.9 + i * 1e-6;
    const g = { ...base.ground!, seq: 100000 + i, reset: false, trail: [[0, t, lat, 51.5], [1, t, lat + 1e-5, 51.5], [2, t, lat + 2e-5, 51.5], [3, t, lat + 3e-5, 51.5]] as TrailPt[] };
    useStore.getState().applyLive(key, { ...base, ground: g });
  }
  await settle(200);
  const tr = trailsFor(key);
  assert.ok(tr.input.n <= TRAIL_CAPS.input && tr.match.n <= TRAIL_CAPS.match && tr.sent.n <= TRAIL_CAPS.sent && tr.classical.n <= TRAIL_CAPS.classical, `${tr.size}`);
  assert.ok(tr.input.n > TRAIL_CAPS.input / 2, "the recent past is kept");
  assert.ok(Object.keys(useStore.getState().live).length <= 3, "one view per source");
  const nodes1 = document.getElementsByTagName("*").length;
  assert.ok(Math.abs(nodes1 - nodes0) < 40, `the page did not grow: ${nodes0} -> ${nodes1}`);

  // a replay of a board run: the clock, the transport, and back to live
  const open = document.querySelector("[data-open-run]") as HTMLButtonElement;
  await act(async () => open.click());
  await settle(600);
  const runBtn = [...document.querySelectorAll("[data-run-picker] button")].find((b) => /run_/.test(b.textContent ?? ""));
  assert.ok(runBtn, "the board's runs are listed");
  await act(async () => (runBtn as HTMLButtonElement).click());
  await settle(1500);
  assert.ok(document.querySelector("[data-transport]"), "the replay's transport");
  assert.ok(document.querySelector("[data-replay-name]"));
  const elapsed = () => document.querySelector("[data-elapsed]")?.textContent;
  const e0 = elapsed();
  await settle(1200);
  assert.notEqual(elapsed(), e0, "the replay plays");
  await act(async () => (document.querySelector("[data-play]") as HTMLButtonElement).click());
  await settle(400);
  const e1 = elapsed();
  await settle(700);
  assert.equal(elapsed(), e1, "paused");
  await act(async () => (document.querySelector("[data-live-button]") as HTMLButtonElement).click());
  await settle(600);
  assert.ok(!document.querySelector("[data-transport]"), "back to live");
  assert.equal((document.querySelector("[data-follow]") as HTMLElement).getAttribute("aria-pressed"), "true", "live follows again");
  assert.ok(!Object.keys(useStore.getState().live).some((k) => k.startsWith("replay:")), "the closed replay left nothing behind");

  await act(async () => root.unmount());
});
