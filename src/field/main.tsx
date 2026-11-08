import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import "../styles.css";
import { initField, isTauri } from "./api";
import FieldApp from "./FieldApp";

// BASIR Station HIL's page: only this one (vite build --mode field). The backend is chosen first (the desktop core,
// or the demo board in a plain browser), then the page starts.
if (isTauri) {
  // the web view's own menu (reload, print, save) is nothing an operator needs
  window.addEventListener("contextmenu", (e) => e.preventDefault());
}

void initField().then(() => {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <FieldApp />
    </StrictMode>,
  );
});
