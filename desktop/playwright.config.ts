import { defineConfig } from "@playwright/test";

// Every test runs twice: with the Windows and with the Mac version.
export default defineConfig({
  testDir: "./scripts/ui-tests",
  globalSetup: "./scripts/ui-tests/serve.mjs",
  fullyParallel: true,
  timeout: 15_000,
  reporter: "dot",
  use: {
    channel: process.env.YAPYAP_UI_CHANNEL ?? "chrome",
    viewport: { width: 600, height: 640 },
  },
  projects: [
    { name: "windows", use: { baseURL: "http://127.0.0.1:1424" } },
    { name: "macos", use: { baseURL: "http://127.0.0.1:1425" } },
  ],
});
