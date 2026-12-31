// Proves the production frontend bundle omits the Dev tab completely, while
// dev-build includes it.
import assert from "node:assert/strict";
import { mkdir, mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { join, resolve, sep } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { build } from "vite";

const root = fileURLToPath(new URL("../", import.meta.url));
const devOnlyMarkers = [
  "Speech model",
  "Words on your screen",
  "fell back to the live model",
  "Live model and clean-up",
  "GPT Realtime 2.1",
  "Last dictations",
];

async function readAllFiles(dir) {
  const entries = await readdir(dir, { withFileTypes: true });
  const files = [];
  for (const entry of entries) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) files.push(...(await readAllFiles(full)));
    else files.push({ path: full, text: await readFile(full, "utf8") });
  }
  return files;
}

test("production build omits Dev tab code and strings; dev-build includes them", async () => {
  const target = resolve(root, "src-tauri/target");
  await mkdir(target, { recursive: true });
  const temporary = await mkdtemp(join(target, "bundle-dev-check-"));
  const prodDir = join(temporary, "dist");
  const devDir = join(temporary, "dist-dev");
  try {
    const prodResult = await build({
      root,
      configFile: resolve(root, "vite.config.ts"),
      mode: "production",
      cacheDir: join(temporary, "cache-prod"),
      logLevel: "silent",
      build: { outDir: prodDir, emptyOutDir: true },
    });
    const prodOutputs = Array.isArray(prodResult) ? prodResult : [prodResult];
    const prodRenderedModules = prodOutputs.flatMap((bundle) =>
      bundle.output
        .filter((item) => item.type === "chunk")
        .flatMap((chunk) =>
          Object.entries(chunk.modules)
            .filter(([, info]) => info.renderedLength > 0)
            .map(([id]) => id),
        ),
    );
    assert.ok(
      !prodRenderedModules.some((id) =>
        id.replaceAll("\\", "/").endsWith("/ui/settings/Dev.tsx"),
      ),
      "production bundle must not render any code from Dev.tsx",
    );
    const prodFiles = await readAllFiles(prodDir);
    assert.ok(prodFiles.length > 0, "production build produced files");
    for (const file of prodFiles) {
      for (const marker of devOnlyMarkers) {
        assert.equal(
          file.text.includes(marker),
          false,
          `production output ${file.path} must not contain "${marker}"`,
        );
      }
    }

    await build({
      root,
      configFile: resolve(root, "vite.config.ts"),
      mode: "dev-build",
      cacheDir: join(temporary, "cache-dev"),
      logLevel: "silent",
      build: { outDir: devDir, emptyOutDir: true },
    });
    const devFiles = await readAllFiles(devDir);
    assert.ok(devFiles.length > 0, "dev-build produced files");
    const devCombined = devFiles.map((file) => file.text).join("\n");
    for (const marker of devOnlyMarkers) {
      assert.ok(
        devCombined.includes(marker),
        `dev-build output must contain "${marker}"`,
      );
    }
  } finally {
    assert.ok(resolve(temporary).startsWith(target + sep));
    await rm(temporary, { recursive: true, force: true });
  }
});
