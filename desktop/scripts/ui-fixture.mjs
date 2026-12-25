// Serves both windows to an ordinary browser, with ui-tests/fake-native.js in
// place of native code. Run it to look at a change:
//   node scripts/ui-fixture.mjs [windows|macos]
// ?new shows the first run; ?key=missing, ?microphone=ask and the like change
// what the fake reports. `fake` in the console presses keys and speaks.
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import react from "@vitejs/plugin-react";
import { createServer } from "vite";
import { platformAlias } from "../platform.config.mjs";

const root = fileURLToPath(new URL("../", import.meta.url));

export function createFixtureServer(port, platform) {
  return createServer({
    configFile: false,
    root,
    resolve: { alias: platformAlias(platform) },
    // The app's own dev server may be running. Different settings must not
    // replace its cached modules.
    cacheDir: resolve(root, `node_modules/.vite-ui-fixture-${platform}`),
    optimizeDeps: { entries: ["index.html", "overlay.html"] },
    plugins: [
      react(),
      {
        name: "fake-native",
        transformIndexHtml: () => [
          {
            tag: "script",
            attrs: { src: "/scripts/ui-tests/fake-native.js" },
            injectTo: "head-prepend",
          },
        ],
      },
    ],
    server: { host: "127.0.0.1", port, strictPort: true },
    logLevel: "warn",
  });
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const platform = process.argv[2] ?? "windows";
  const server = await createFixtureServer(1422, platform);
  await server.listen();
  console.log(`YapYap for ${platform}: http://localhost:1422/ and /overlay.html`);
}
