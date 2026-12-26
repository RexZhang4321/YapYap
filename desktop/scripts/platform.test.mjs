import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { build } from "vite";
import react from "@vitejs/plugin-react";
import { resolvePlatform, platformAlias } from "../platform.config.mjs";
import * as windows from "../src/platform/platform.windows.ts";
import * as macos from "../src/platform/platform.macos.ts";
import * as unsupported from "../src/platform/platform.unsupported.ts";
import { acceptableShortcut } from "../src/shortcuts.ts";

const root = fileURLToPath(new URL("../", import.meta.url));

test("build target selection honors Tauri's target, rejects conflicts and supports browser overrides", () => {
  const select = options => resolvePlatform({ target: null, override: null, ...options });
  assert.equal(select({ target: "windows", host: "darwin" }), "windows");
  assert.equal(select({ target: "darwin", host: "win32" }), "macos");
  assert.equal(select({ override: "windows", host: "darwin" }), "windows");
  assert.equal(select({ host: "darwin" }), "macos");
  assert.equal(select({ host: "linux" }), "unsupported");
  assert.throws(() => select({ target: "windows", override: "macos" }), /conflicts/);
  assert.throws(() => select({ override: "typo" }), /must be/);
  assert.throws(() => platformAlias("typo"), /Unknown/);
});

test("each platform names keys and system apps the way its users know them", () => {
  const shortcut = "Ctrl+Alt+Super+F8";
  assert.deepEqual(windows.shortcutKeys(shortcut), ["Ctrl", "Alt", "Win", "F8"]);
  assert.deepEqual(macos.shortcutKeys(shortcut), ["⌃", "⌥", "⌘", "F8"]);
  assert.equal(windows.shortcutName(shortcut), "Ctrl+Alt+Win+F8");
  assert.equal(macos.shortcutName(shortcut), "Control+Option+Command+F8");
  assert.deepEqual(macos.shortcutKeys("Shift+Super+PageUp"), ["⇧", "⌘", "Page Up"]);
  assert.deepEqual(windows.shortcutKeys("Ctrl+Up"), ["Ctrl", "↑"]);
  assert.deepEqual(windows.shortcutKeys(""), []);
  assert.match(windows.keyStore, /Windows Credential Manager/);
  assert.match(macos.keyStore, /macOS Keychain/);
  assert.equal(windows.asksToType, false);
  assert.equal(macos.asksToType, true);
  assert.equal(unsupported.supported, false);
  // The Mac test also covers what is hard to paste: Chinese, emoji, a new line.
  assert.match(macos.insertionTestText, /\n你好 😀/);
});

test("YapYap and YapYap Dev start with keys one hand can press, and not the same ones", () => {
  const names = (platform) =>
    [platform.defaultShortcut, platform.devShortcut].map(platform.shortcutName);
  assert.deepEqual(names(windows), ["Ctrl+Alt+D", "Ctrl+Alt+F"]);
  assert.deepEqual(names(macos), ["Option+D", "Option+F"]);
  for (const { defaultShortcut, devShortcut } of [windows, macos, unsupported])
    for (const shortcut of [defaultShortcut, devShortcut])
      assert.ok(acceptableShortcut(shortcut), shortcut);
});

test("Node conditions select the same named modules for non-bundled tests", () => {
  for (const target of ["windows", "macos", "unsupported"]) {
    const result = spawnSync(process.execPath, [
      "--experimental-transform-types", `--conditions=yapyap-${target}`, "--input-type=module", "-e",
      'import { platformName } from "#platform"; process.stdout.write(platformName);',
    ], { cwd: root, encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, target);
  }
});

test("both windows are built for one platform only", async () => {
  for (const target of ["windows", "macos"]) {
    const result = await build({
      configFile: false, root, plugins: [react()],
      resolve: { alias: platformAlias(target) }, logLevel: "silent",
      build: { write: false, rollupOptions: { input: { main: `${root}index.html`, overlay: `${root}overlay.html` } } },
    });
    const chunks = result.output.filter(item => item.type === "chunk");
    const modules = chunks.flatMap(chunk => Object.keys(chunk.modules));
    assert.ok(modules.some(id => id.endsWith(`platform.${target}.ts`)));
    assert.ok(!modules.some(id => /platform\.(windows|macos|unsupported)\.ts$/.test(id) && !id.endsWith(`platform.${target}.ts`)));
    const source = chunks.map(chunk => chunk.code).join("\n");
    const own = target === "windows" ? "Windows Credential Manager" : "macOS Keychain";
    const other = target === "windows" ? "macOS Keychain" : "Windows Credential Manager";
    assert.ok(source.includes(own));
    assert.equal(source.includes(other), false);
  }
});
