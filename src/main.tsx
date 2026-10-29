import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import App from "./App";
import { initApi } from "./lib/api";
import "./styles.css";

// the backend is chosen first (the desktop core, or the demo in a plain browser), then the app starts
void initApi().then(() => {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <App />
    </StrictMode>,
  );
});
