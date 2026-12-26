// Builds "YapYap Dev" for this computer: the app from this commit with its own
// name, icon, key and settings, so it can sit next to the released YapYap.
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const text = (command, args) =>
  spawnSync(command, args, { cwd: root, encoding: "utf8" }).stdout?.trim() ?? "";

// macOS ties permissions to the signature. An ad-hoc one changes with every
// build, a certificate keeps what the user allowed.
function signingIdentity() {
  if (process.env.YAPYAP_SIGNING_IDENTITY) return process.env.YAPYAP_SIGNING_IDENTITY;
  // Keychain listing order varies, so prefer by kind: Developer ID requirements
  // follow the team and survive certificate renewal. Use the fingerprint, since
  // an expired certificate may share the valid one's name.
  const valid = text("security", ["find-identity", "-v", "-p", "codesigning"]);
  const identities = [...valid.matchAll(/^\s*\d+\)\s+([0-9A-F]{40})\s+"([^"]+)"/gm)];
  const match = ["Developer ID Application:", "Apple Development:"]
    .map((kind) => identities.find((identity) => identity[2].startsWith(kind)))
    .find(Boolean) ?? identities[0];
  console.log(match
    ? `Signing with "${match[2]}": what you allow it carries over to the next build.`
    : "Signing ad hoc: macOS asks for every permission again after each build.");
  return match?.[1] ?? "-";
}

const bundle = { win32: "nsis", darwin: "app" }[process.platform];
if (!bundle) throw new Error("The dev build is for Windows and macOS.");
const env = { ...process.env };
if (bundle === "app") env.APPLE_SIGNING_IDENTITY = signingIdentity();

const { version: released } = JSON.parse(readFileSync(`${root}src-tauri/tauri.conf.json`, "utf8"));
// Settings show this, so it's clear which build someone is talking about.
const version = `${released}+${text("git", ["describe", "--always", "--dirty", "--exclude", "*"])}`;
const result = spawnSync(process.execPath, [
  "node_modules/@tauri-apps/cli/tauri.js", "build", "--ci", "--bundles", bundle,
  "--config", "src-tauri/tauri.dev.conf.json", "--config", JSON.stringify({ version }),
], { cwd: root, env, stdio: "inherit" });
if (result.status !== 0) process.exit(result.status ?? 1);
console.log(`Built YapYap Dev ${version}.`);
