// Builds the updater's latest.json from a GitHub release's assets and uploads it.
//
// The release workflow runs this once, after every platform has uploaded its
// installer and .sig file, so the manifest is written by one job instead of
// being merged by several jobs racing each other. It fails when a platform is
// missing: a latest.json without, say, the Windows entry would leave those
// users on the old version without any error.
//
// Usage (CI): node scripts/updater-manifest.mjs --repo owner/name --release-id 123 --tag v0.2.0
// Needs GITHUB_TOKEN with contents: write.

import { parseArgs } from "node:util";
import { pathToFileURL } from "node:url";

// Every platform the app ships an updater package for. Keys are the targets
// the Tauri updater looks up in latest.json.
export const REQUIRED_PLATFORMS = [
  "windows-x86_64",
  "darwin-aarch64",
  "darwin-x86_64",
];

const MANIFEST_NAME = "latest.json";

function platformsFor(assetName) {
  if (/_x64-setup\.exe$/.test(assetName)) return ["windows-x86_64"];
  if (assetName.endsWith(".app.tar.gz")) {
    if (assetName.includes("universal"))
      return ["darwin-aarch64", "darwin-x86_64"];
    if (assetName.includes("aarch64")) return ["darwin-aarch64"];
    if (assetName.includes("x64") || assetName.includes("x86_64"))
      return ["darwin-x86_64"];
  }
  return [];
}

/**
 * @param {object} input
 * @param {string} input.version app version without the leading "v"
 * @param {string} input.repo "owner/name"
 * @param {string} input.tag release tag, e.g. "v0.2.0"
 * @param {string} [input.notes]
 * @param {string} input.pubDate RFC 3339 time
 * @param {string[]} input.assetNames every asset name on the release
 * @param {Record<string, string>} input.signatures .sig asset name -> its text
 */
export function buildUpdaterManifest({
  version,
  repo,
  tag,
  notes = "",
  pubDate,
  assetNames,
  signatures,
}) {
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Version "${version}" is not semver.`);
  }
  const names = new Set(assetNames);
  const platforms = {};
  for (const name of [...names].sort()) {
    for (const platform of platformsFor(name)) {
      const signatureName = `${name}.sig`;
      if (!names.has(signatureName)) {
        throw new Error(
          `${name} has no ${signatureName}; was the updater private key set for the build?`,
        );
      }
      const signature = (signatures[signatureName] ?? "").trim();
      if (!signature) throw new Error(`${signatureName} is empty.`);
      if (platforms[platform]) {
        throw new Error(
          `Two packages claim ${platform}: ${platforms[platform].name} and ${name}.`,
        );
      }
      platforms[platform] = {
        name,
        signature,
        url: `https://github.com/${repo}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(name)}`,
      };
    }
  }
  const missing = REQUIRED_PLATFORMS.filter((platform) => !platforms[platform]);
  if (missing.length) {
    throw new Error(
      `No updater package for ${missing.join(", ")}. Assets: ${[...names].join(", ") || "none"}`,
    );
  }
  return {
    version,
    notes,
    pub_date: pubDate,
    platforms: Object.fromEntries(
      Object.entries(platforms)
        .sort(([a], [b]) => a.localeCompare(b))
        .map(([platform, { signature, url }]) => [
          platform,
          { signature, url },
        ]),
    ),
  };
}

async function github(
  path,
  { token, accept = "application/vnd.github+json", ...init } = {},
) {
  const url = path.startsWith("https://")
    ? path
    : `https://api.github.com${path}`;
  const response = await fetch(url, {
    ...init,
    headers: {
      Accept: accept,
      Authorization: `Bearer ${token}`,
      "X-GitHub-Api-Version": "2022-11-28",
      "User-Agent": "yapyap-release",
      ...init.headers,
    },
  });
  if (!response.ok) {
    throw new Error(
      `${init.method ?? "GET"} ${url} failed: ${response.status} ${await response.text()}`,
    );
  }
  return response;
}

async function main() {
  const { values } = parseArgs({
    options: {
      repo: { type: "string" },
      "release-id": { type: "string" },
      tag: { type: "string" },
    },
  });
  const token = process.env.GITHUB_TOKEN;
  if (!values.repo || !values["release-id"] || !values.tag || !token) {
    throw new Error("Need --repo, --release-id, --tag and GITHUB_TOKEN.");
  }
  const { repo, tag } = values;
  const releaseId = values["release-id"];

  const release = await (
    await github(`/repos/${repo}/releases/${releaseId}`, { token })
  ).json();
  const assets = [];
  for (let page = 1; ; page += 1) {
    const batch = await (
      await github(
        `/repos/${repo}/releases/${releaseId}/assets?per_page=100&page=${page}`,
        { token },
      )
    ).json();
    assets.push(...batch);
    if (batch.length < 100) break;
  }

  const signatures = {};
  for (const asset of assets.filter((a) => a.name.endsWith(".sig"))) {
    const response = await github(
      `/repos/${repo}/releases/assets/${asset.id}`,
      {
        token,
        accept: "application/octet-stream",
      },
    );
    signatures[asset.name] = await response.text();
  }

  const manifest = buildUpdaterManifest({
    version: tag.replace(/^v/, ""),
    repo,
    tag,
    notes: release.body ?? "",
    pubDate: new Date().toISOString(),
    assetNames: assets.map((a) => a.name),
    signatures,
  });

  for (const old of assets.filter((a) => a.name === MANIFEST_NAME)) {
    await github(`/repos/${repo}/releases/assets/${old.id}`, {
      token,
      method: "DELETE",
    });
  }
  const uploadUrl = release.upload_url.replace(/\{.*\}$/, "");
  await github(`${uploadUrl}?name=${MANIFEST_NAME}`, {
    token,
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(manifest, null, 2),
  });
  console.log(
    `Uploaded ${MANIFEST_NAME} for ${Object.keys(manifest.platforms).join(", ")}.`,
  );
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
