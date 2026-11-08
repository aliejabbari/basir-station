import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import "../styles.css";
import { initField, isTauri } from "./api";
import FieldApp from "./FieldApp";

// BASIR Station HIL's page: only this one (vite build --mode field). The backend is chosen first (the desktop core,
// or the demo board in a plain browser), then the page starts.
if (isTauri) {
  // the web view's own menu and shortcuts (print and its save-as-PDF dialog, save, open, find, view source) are
  // nothing an operator needs: the page offers its one function only
  window.addEventListener("contextmenu", (e) => e.preventDefault());
  window.addEventListener(
    "keydown",
    (e) => {
      const k = e.key.toLowerCase();
      if (((e.ctrlKey || e.metaKey) && ["p", "s", "o", "f", "g", "u", "j"].includes(k)) || ["F3", "F7", "F12"].includes(e.key)) e.preventDefault();
    },
    true,
  );
}

void initField().then(() => {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <FieldApp />
    </StrictMode>,
  );
});
