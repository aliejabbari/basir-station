import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig, type Plugin } from "vite";

// Tauri expects a fixed dev port and serves the built files itself in production.
const host = process.env.TAURI_DEV_HOST;

/** `--mode field`: BASIR Station HIL's page only. index.html starts src/field/main.tsx instead of the station's app, so
 * nothing else of the station is reachable from the bundle (dist-field/). */
function fieldEdition(): Plugin {
  return {
    name: "basir-field-edition",
    transformIndexHtml: {
      order: "pre",
      handler: (html) => {
        if (!html.includes('src="/src/main.tsx"')) throw new Error("index.html no longer starts /src/main.tsx");
        return html.replace('src="/src/main.tsx"', 'src="/src/field/main.tsx"').replace(/<title>[^<]*<\/title>/, "<title>بصیر استیشن HIL</title>");
      },
    },
  };
}

export default defineConfig(({ mode }) => {
  const field = mode === "field";
  return {
    plugins: [react(), tailwindcss(), ...(field ? [fieldEdition()] : [])],
    clearScreen: false,
    server: {
      port: 1420,
      strictPort: true,
      host: host || false,
      hmr: host ? { protocol: "ws", host, port: 1421 } : undefined,
      watch: { ignored: ["**/src-tauri/**", "**/crates/**", "**/target/**"] },
    },
    build: {
      target: "es2022",
      sourcemap: false,
      chunkSizeWarningLimit: 1200,
      outDir: field ? "dist-field" : "dist",
    },
  };
});
