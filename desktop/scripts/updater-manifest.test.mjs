import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import {
  buildUpdaterManifest,
  REQUIRED_PLATFORMS,
} from "./updater-manifest.mjs";

const base = {
  version: "0.2.0",
  repo: "RexZhang4321/YapYap",
  tag: "v0.2.0",
  notes: "Fixes",
  pubDate: "2026-12-12T00:00:00.000Z",
};
const releaseAssets = [
  "YapYap_0.2.0_x64-setup.exe",
  "YapYap_0.2.0_x64-setup.exe.sig",
  "YapYap_0.2.0_universal.app.tar.gz",
  "YapYap_0.2.0_universal.app.tar.gz.sig",
  "YapYap_0.2.0_universal.dmg",
];
const signatures = {
  "YapYap_0.2.0_x64-setup.exe.sig": "win-sig\n",
  "YapYap_0.2.0_universal.app.tar.gz.sig": "mac-sig",
};

test("universal macOS package serves both Mac architectures and Windows gets its installer", () => {
  const manifest = buildUpdaterManifest({
    ...base,
    assetNames: releaseAssets,
    signatures,
  });
  assert.deepEqual(
    Object.keys(manifest.platforms),
    REQUIRED_PLATFORMS.toSorted(),
  );
  assert.equal(manifest.version, "0.2.0");
  assert.equal(manifest.platforms["windows-x86_64"].signature, "win-sig");
  assert.equal(
    manifest.platforms["windows-x86_64"].url,
    "https://github.com/RexZhang4321/YapYap/releases/download/v0.2.0/YapYap_0.2.0_x64-setup.exe",
  );
  assert.equal(
    manifest.platforms["darwin-aarch64"].url,
    manifest.platforms["darwin-x86_64"].url,
  );
  assert.equal(manifest.platforms["darwin-x86_64"].signature, "mac-sig");
});

test("stable-named download copies don't confuse the manifest", () => {
  const manifest = buildUpdaterManifest({
    ...base,
    assetNames: [...releaseAssets, "YapYap-Windows-x64-setup.exe", "YapYap-macOS-universal.dmg"],
    signatures,
  });
  assert.match(manifest.platforms["windows-x86_64"].url, /YapYap_0\.2\.0_x64-setup\.exe$/);
});

test("a release missing a platform or a signature fails instead of stranding users", () => {
  assert.throws(
    () =>
      buildUpdaterManifest({
        ...base,
        assetNames: releaseAssets.filter((name) => !name.includes("setup")),
        signatures,
      }),
    /No updater package for windows-x86_64/,
  );
  assert.throws(
    () =>
      buildUpdaterManifest({
        ...base,
        assetNames: releaseAssets.filter(
          (name) => name !== "YapYap_0.2.0_universal.app.tar.gz.sig",
        ),
        signatures,
      }),
    /has no .*\.sig/,
  );
  assert.throws(
    () =>
      buildUpdaterManifest({
        ...base,
        assetNames: releaseAssets,
        signatures: { ...signatures, "YapYap_0.2.0_x64-setup.exe.sig": " " },
      }),
    /is empty/,
  );
  assert.throws(
    () =>
      buildUpdaterManifest({
        ...base,
        version: "v0.2",
        assetNames: releaseAssets,
        signatures,
      }),
    /semver/,
  );
});

test("app config points the updater at GitHub's latest release and keeps local builds unsigned", () => {
  const config = JSON.parse(
    readFileSync(
      new URL("../src-tauri/tauri.conf.json", import.meta.url),
      "utf8",
    ),
  );
  assert.deepEqual(config.plugins.updater.endpoints, [
    "https://github.com/RexZhang4321/YapYap/releases/latest/download/latest.json",
  ]);
  assert.equal(config.plugins.updater.windows.installMode, "quiet");
  assert.equal(config.bundle.createUpdaterArtifacts, undefined);
  const release = JSON.parse(
    readFileSync(
      new URL("../src-tauri/tauri.release.conf.json", import.meta.url),
      "utf8",
    ),
  );
  assert.equal(release.bundle.createUpdaterArtifacts, true);
});

test("update bar shows progress, the restart action, and nothing when idle", async () => {
  const { updateBarView } = await import("../src/updateStatus.ts");
  assert.equal(updateBarView({ state: "idle" }), null);
  assert.deepEqual(updateBarView({ state: "downloading", version: "0.2.0", percent: 140 }), {
    text: "Updating YapYap to 0.2.0…",
    action: null,
    progress: 100,
  });
  assert.equal(updateBarView({ state: "ready", version: "0.2.0" }).action, "Restart to update");
  assert.match(updateBarView({ state: "waiting", version: "0.2.0" }).text, /when this dictation finishes/);
  assert.equal(updateBarView({ state: "installing", version: "0.2.0" }).action, null);
});
