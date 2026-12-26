// Builds "YapYap Dev" and installs it at /Applications/YapYap Dev.app. The
// released app next to it stays as it is.
import { spawnSync } from "node:child_process";
import { existsSync, rmSync } from "node:fs";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const built = `${root}src-tauri/target/release/bundle/macos/YapYap Dev.app`;
const installed = "/Applications/YapYap Dev.app";

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { cwd: root, encoding: "utf8", ...options });
  if (result.error) throw result.error;
  return result;
}

function must(command, args, options) {
  const result = run(command, args, { stdio: "inherit", ...options });
  if (result.status !== 0) {
    console.error(`${command} ${args.join(" ")} failed.`);
    process.exit(result.status ?? 1);
  }
}

function runningPids() {
  const out = run("pgrep", ["-f", "YapYap Dev.app/Contents/MacOS/yapyap-dev"]).stdout ?? "";
  return out.split("\n").filter(Boolean);
}

if (!process.argv.includes("--skip-build")) must(process.execPath, ["scripts/build-dev.mjs"]);
if (!existsSync(built)) {
  console.error(`No build found at ${built}.`);
  process.exit(1);
}

// Stopping clears the running session's in-memory audio and text.
for (const pid of runningPids()) run("kill", [pid]);
for (let attempt = 0; attempt < 50 && runningPids().length; attempt++) {
  run("sleep", ["0.1"]);
}
for (const pid of runningPids()) run("kill", ["-KILL", pid]);

rmSync(installed, { recursive: true, force: true });
must("ditto", [built, installed]);
must("codesign", ["--verify", "--deep", "--strict", installed]);
const signature = run("codesign", ["-dr", "-", installed]);
const requirement = `${signature.stdout}${signature.stderr}`.match(/designated => .*/)?.[0] ?? "";
console.log(`Installed ${installed}\n${requirement}`);
if (!process.argv.includes("--no-launch")) must("open", [installed]);
