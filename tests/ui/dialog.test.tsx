// The dialog's focus: the field the operator types in keeps the focus while the page behind the dialog
// re-renders (every board snapshot re-renders it and hands the dialog a new `onClose`). Before the fix the
// dialog's effect depended on `onClose`, ran again on each of those renders and moved the focus to the
// first button in it, the header's close (X) button, two or three characters into the name field.
import assert from "node:assert/strict";
import { test } from "node:test";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";

import { Dialog } from "../../src/components/ui";

function Page({ tick, fields = true }: { tick: number; fields?: boolean }) {
  const [open, setOpen] = useState(true);
  return (
    <div data-tick={tick}>
      {/* a new function on every render, as the pages write it */}
      <Dialog open={open} onClose={() => setOpen(false)} title="HIL">
        {fields ? <input id="name" defaultValue="" /> : <p>text only</p>}
      </Dialog>
      {!open && <span id="closed" />}
    </div>
  );
}

function mount() {
  const el = document.createElement("div");
  document.body.appendChild(el);
  return createRoot(el);
}

test("the first focus goes to the dialog's field, never to its close button", async () => {
  const root = mount();
  await act(async () => root.render(<Page tick={0} />));
  assert.equal(document.activeElement, document.getElementById("name"));
  await act(async () => root.unmount());
});

test("typing while the page behind re-renders keeps the focus in the field", async () => {
  const root = mount();
  await act(async () => root.render(<Page tick={0} />));
  const input = document.getElementById("name") as HTMLInputElement;
  for (let i = 1; i <= 6; i++) {
    input.value += "ab"[i % 2];
    await act(async () => root.render(<Page tick={i} />));
    assert.equal(document.activeElement, input, `focus moved after re-render ${i}`);
  }
  const close = document.querySelector('[aria-label="close"]');
  assert.notEqual(document.activeElement, close);
  await act(async () => root.unmount());
});

test("a dialog without fields focuses itself, so Escape still closes it", async () => {
  const root = mount();
  await act(async () => root.render(<Page tick={0} fields={false} />));
  assert.equal(document.activeElement?.getAttribute("role"), "dialog");
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  assert.ok(document.getElementById("closed"), "Escape closed it");
  await act(async () => root.unmount());
});

test("Escape closes only the dialog on top", async () => {
  function Two() {
    const [outer, setOuter] = useState(true);
    const [inner, setInner] = useState(true);
    return (
      <>
        <Dialog open={outer} onClose={() => setOuter(false)} title="outer">
          <input id="outer" />
        </Dialog>
        <Dialog open={inner} onClose={() => setInner(false)} title="inner" z={60}>
          <input id="inner" />
        </Dialog>
        <span id="state">{`${outer}/${inner}`}</span>
      </>
    );
  }
  const root = mount();
  await act(async () => root.render(<Two />));
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  assert.equal(document.getElementById("state")?.textContent, "true/false");
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  assert.equal(document.getElementById("state")?.textContent, "false/false");
  await act(async () => root.unmount());
});
