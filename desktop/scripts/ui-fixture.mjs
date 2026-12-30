// Serves both windows to an ordinary browser, with ui-tests/fake-native.js in
// place of native code. Run it to look at a change:
//   node scripts/ui-fixture.mjs [windows|macos]
// ?new shows the first run; ?key=missing, ?microphone=ask and the like change
// what the fake reports. `fake` in the console presses keys and speaks.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { build, createServer, preview } from "vite";
import { platformAlias } from "../platform.config.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));
const script = "scripts/ui-tests/fake-native.js";

const fakeNative = {
  name: "fake-native",
  transformIndexHtml: {
    order: "post",
    handler: () => [
      { tag: "script", attrs: { src: `/${script}` }, injectTo: "head-prepend" },
    ],
  },
  generateBundle() {
    this.emitFile({
      type: "asset",
      fileName: script,
      source: readFileSync(resolve(root, script)),
    });
  },
};

const options = (platform) => ({
  configFile: false,
  root,
  resolve: { alias: platformAlias(platform) },
  plugins: [react(), fakeNative],
  logLevel: "warn",
});
const address = (port) => ({ host: "127.0.0.1", port, strictPort: true });

/** The windows as they are in the source, for looking at a change. */
export function createFixtureServer(port, platform) {
  return createServer({
    ...options(platform),
    // The app's own dev server may be running. Different settings must not
    // replace its cached modules.
    cacheDir: resolve(root, `node_modules/.vite-ui-fixture-${platform}`),
    optimizeDeps: { entries: ["index.html", "overlay.html"] },
    server: address(port),
  });
}

/** The windows as they ship, under the app's own content policy. */
export async function serveBuilt(port, platform, mode) {
  const outDir = resolve(
    root,
    `node_modules/.ui-tests-${platform}${mode ? `-${mode}` : ""}`,
  );
  await build({
    ...options(platform),
    ...(mode ? { mode } : {}),
    build: {
      outDir,
      emptyOutDir: true,
      rollupOptions: { input: { main: "index.html", overlay: "overlay.html" } },
    },
  });
  const { app } = JSON.parse(
    readFileSync(resolve(root, "src-tauri/tauri.conf.json"), "utf8"),
  );
  return preview({
    configFile: false,
    root,
    logLevel: "warn",
    build: { outDir },
    preview: {
      ...address(port),
      headers: { "content-security-policy": app.security.csp },
    },
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const platform = process.argv[2] ?? "windows";
  const server = await createFixtureServer(1422, platform);
  await server.listen();
  console.log(`YapYap for ${platform}: http://127.0.0.1:1422/ and /overlay.html`);
}
