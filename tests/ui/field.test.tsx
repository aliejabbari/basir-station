// BASIR Station HIL's page on its demo board (no Tauri, no board): searching, the board found and shown, the current
// dataset and the list with the ones that cannot be replayed, the one switch with its confirmation, and the states
// around it (no wired 10.0.0.x port, several boards, a board on its flight config, a refused login, sudo refusing).
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";

import { setFieldBackend } from "../../src/field/api";
import { DemoField, type Scenario } from "../../src/field/demo";
import FieldApp from "../../src/field/FieldApp";
import { fa } from "../../src/field/strings";
import { netFa } from "../../src/i18n/net";

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
async function settle(ms = 120) {
  await act(async () => {
    await wait(ms);
  });
}
const text = () => document.body.textContent ?? "";
const $ = <T extends Element = HTMLElement>(sel: string) => document.querySelector<T>(sel);

after(() => {
  setTimeout(() => process.exit(0), 50).unref();
});

async function open(scenario: Scenario, tweak?: (b: DemoField) => void): Promise<{ root: Root; close: () => Promise<void> }> {
  try {
    localStorage.clear();
  } catch {
    // no storage: Persian by default anyway
  }
  const b = new DemoField(scenario, 0);
  tweak?.(b);
  setFieldBackend(b);
  document.body.innerHTML = '<div id="root"></div>';
  const root = createRoot(document.getElementById("root")!);
  await act(async () => {
    root.render(<FieldApp />);
  });
  await settle();
  return {
    root,
    close: async () => {
      await act(async () => root.unmount());
    },
  };
}

function click(el: Element | null) {
  assert.ok(el, "the element is there");
  (el as HTMLElement).click();
}

function button(label: string): HTMLButtonElement | null {
  return [...document.querySelectorAll("button")].find((b) => b.textContent?.trim() === label) ?? null;
}

test("it finds the board by itself and shows it, its dataset and the list", async () => {
  const p = await open("one");
  assert.ok($("[data-state=connected]"), text());
  assert.equal(document.documentElement.dir, "rtl", "Persian first");
  const board = $("[data-section=board]")!.textContent!;
  assert.ok(board.includes("vns-04") && board.includes("1423125014304") && board.includes("10.0.0.3") && board.includes(fa.auth.password), board);
  const cur = $("[data-section=current]")!.textContent!;
  assert.ok(cur.includes("کاشان") && cur.includes("Kashan_2") && cur.includes("۱۴٬۲۱۲"), cur);
  assert.ok($("[data-section=basir]")!.textContent!.includes("BASIR همین داده را اجرا می‌کند"), "BASIR runs it");
  const rows = [...document.querySelectorAll("[data-dataset]")].map((r) => r.getAttribute("data-dataset"));
  assert.deepEqual(rows, ["Kashan_2", "Abyek_1", "15_2023-11-21_20-57-20", "Varamin_3", "Hadi_1", "mostafalogger_rgb_full"]);
  const radio = (n: string) => $<HTMLInputElement>(`[data-dataset="${n}"] input[type=radio]`)!;
  assert.ok(!radio("Abyek_1").disabled && radio("Kashan_2").disabled, "the current one is not offered");
  assert.ok(!radio("Varamin_3").disabled && !radio("Hadi_1").disabled, "short coverage or no positions: still chosen, with a warning");
  assert.ok($('[data-dataset="Varamin_3"]')!.textContent!.includes(fa.warning.no_dem));
  assert.ok($('[data-dataset="Hadi_1"]')!.textContent!.includes(fa.warning.no_track));
  assert.ok(radio("mostafalogger_rgb_full").disabled, "a table without images cannot be replayed");
  assert.ok($('[data-dataset="mostafalogger_rgb_full"]')!.textContent!.includes(fa.problem.no_images));
  assert.ok(button(fa.switch)!.disabled, "nothing chosen yet");
  assert.ok(text().includes(fa.pickOne));
  await p.close();
});

test("one button switches, after one confirmation, and says when it is done", async () => {
  const p = await open("one");
  click($('[data-dataset="Abyek_1"] input[type=radio]'));
  await settle(30);
  click(button(fa.switch));
  await settle(30);
  assert.ok($("[role=alertdialog]")!.textContent!.includes("آبیک · Abyek_1"), "the confirmation names the dataset");
  click(button(fa.confirmYes));
  await settle(200);
  const done = $("[data-state=done]");
  assert.ok(done && done.textContent!.includes("Abyek_1") && done.textContent!.includes("۹٬۸۷۶"), text());
  assert.ok(done!.textContent!.includes(".station.bak"), "where the old text was kept");
  assert.ok($("[data-section=current]")!.textContent!.includes("آبیک"), "the current dataset is the new one");
  assert.ok($<HTMLInputElement>('[data-dataset="Kashan_2"] input[type=radio]')!.disabled === false, "and Kashan can be chosen again");
  // cancel leaves everything as it was
  click($('[data-dataset="Kashan_2"] input[type=radio]'));
  await settle(30);
  click(button(fa.switch));
  await settle(30);
  click(button(fa.cancel));
  await settle(30);
  assert.ok(!$("[role=alertdialog]") && $("[data-section=current]")!.textContent!.includes("آبیک"));
  await p.close();
});

test("without a wired 10.0.0.x port it shows the station's banner and searches nothing", async () => {
  const p = await open("nonet");
  assert.ok($("[data-section=net-banner]")!.textContent!.includes(netFa.title), text());
  assert.ok(text().includes("10.0.0.1") && text().includes(netFa.linuxCmd), "how to set 10.0.0.1/24 on this computer (the demo says Linux)");
  assert.ok($("[data-state=searching]") && !$("[data-state=connected]"));
  await p.close();
});

test("a board on its flight config is shown read-only: no list to choose from, no button", async () => {
  const p = await open("flight");
  assert.ok($("[data-section=flight-camera]")!.textContent!.includes("INS"), text());
  assert.ok(!$("[data-section=switch]") && !$("[data-section=current]") && !document.querySelector("input[type=radio]"));
  assert.ok(!text().includes("Kashan_2"), "flight only shows the camera check");
  await p.close();
});

test("several boards: the operator picks one", async () => {
  const p = await open("many");
  const pick = $("[data-state=pick]")!;
  assert.ok(pick.textContent!.includes("vns-02") && pick.textContent!.includes("vns-04"), text());
  const second = [...pick.querySelectorAll("li")].find((li) => li.textContent!.includes("10.0.0.3"))!;
  click(second.querySelector("button"));
  await settle();
  assert.ok($("[data-section=board]")!.textContent!.includes("vns-04"));
  await p.close();
});

test("a board no password opens is said, and the search goes on", async () => {
  const p = await open("refused");
  assert.ok($("[data-state=searching]") && $("[data-state=refused]")!.textContent!.includes("10.0.0.3"), text());
  await p.close();
});

test("sudo refusing the password is a short Persian message", async () => {
  const p = await open("sudo");
  click($('[data-dataset="Abyek_1"] input[type=radio]'));
  await settle(30);
  click(button(fa.switch));
  await settle(30);
  click(button(fa.confirmYes));
  await settle(200);
  assert.ok($("[data-state=error]")!.textContent!.includes(fa.errors["sudo.rejected"]), text());
  assert.ok($("[data-section=current]")!.textContent!.includes("کاشان"), "nothing changed");
  await p.close();
});

test("manual SSH passes the selected IP and exact password to the backend", async () => {
  let attempt: [string, string | undefined] | undefined;
  const p = await open("refused", (b) => {
    b.connect = async (ip: string, password?: string) => {
      attempt = [ip, password];
      throw { code: "field.login_refused", message: "refused" };
    };
  });
  const form = $<HTMLFormElement>("form")!;
  const ip = form.querySelector("select")!;
  const password = form.querySelector("input[type=password]") as HTMLInputElement;
  await act(async () => {
    ip.value = "10.0.0.4";
    ip.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await act(async () => {
    password.value = " exact password ";
    form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  await settle();
  assert.deepEqual(attempt, ["10.0.0.4", " exact password "]);
  assert.ok($("form + [role=alert]")?.textContent?.includes(fa.errors["field.login_refused"]));
  assert.equal($<HTMLInputElement>("input[type=password]")?.value, "");
  await p.close();
});
