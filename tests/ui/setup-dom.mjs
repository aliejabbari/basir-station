// A browser window for the UI tests (happy-dom), installed before any module loads (node --import):
// React, Leaflet and the app read `window` and `document` when they are imported.
import { Window } from "happy-dom";

const win = new Window({ url: "http://localhost/", width: 1400, height: 900 });
const g = globalThis;
const names = ["document", "navigator", "location", "HTMLElement", "HTMLInputElement", "FormData", "HTMLCanvasElement", "Node", "Element", "Event", "CustomEvent", "EventTarget", "UIEvent", "KeyboardEvent", "MouseEvent", "PointerEvent", "WheelEvent", "FocusEvent", "Text", "DocumentFragment", "IntersectionObserver",
  "localStorage", "sessionStorage", "getComputedStyle", "requestAnimationFrame", "cancelAnimationFrame", "MutationObserver", "ResizeObserver", "matchMedia", "DOMParser", "SVGElement", "Image", "screen", "devicePixelRatio"];
g.window = win;
for (const k of names) {
  if (k in win) Object.defineProperty(g, k, { value: typeof win[k] === "function" && /^[a-z]/.test(k) ? win[k].bind(win) : win[k], configurable: true, writable: true });
}
g.IS_REACT_ACT_ENVIRONMENT = true;
