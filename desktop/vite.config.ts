import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import { platformAlias, resolvePlatform } from "./platform.config.mjs";
// @ts-expect-error type error without @types/node package
import process from "node:process";
const host = process.env.TAURI_DEV_HOST;

/** The dev build says its own name everywhere, like `app_name!` in native code. */
const devName: Plugin = {
  name: "yapyap-dev-name",
  enforce: "pre",
  transform: (code, id) =>
    id.includes("node_modules")
      ? null
      : { code: code.replaceAll("YapYap", "YapYap Dev"), map: null },
};

// https://vite.dev/config/
export default defineConfig(({ mode }) => ({
  plugins: [react(), ...(mode === "dev-build" ? [devName] : [])],
  resolve: { alias: platformAlias() },
  cacheDir: `node_modules/.vite-${resolvePlatform()}`,
  // Scan both windows before serving either one, including overlay-only IPC.
  optimizeDeps: { entries: ["index.html", "overlay.html"] },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  build: {
    rollupOptions: { input: { main: "index.html", overlay: "overlay.html" } },
  },
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
