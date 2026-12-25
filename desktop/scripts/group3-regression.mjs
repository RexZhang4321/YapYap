// Every check that is safe to repeat, in one go: both platforms' logic, native
// code, both windows in a browser, and the search for leaked keys. Nothing here
// reaches OpenAI, a microphone or another app.
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));

function run(label, command, args, cwd = root) {
  console.log(`\nChecking: ${label}`);
  const result = spawnSync(command, args, { cwd, stdio: "inherit", env: process.env });
  if (result.error) throw result.error;
  if (result.status !== 0) process.exit(result.status ?? 1);
}

run("Windows logic", process.execPath, ["--run", "test"]);
run("Mac logic", process.execPath, ["--run", "test:macos"]);
run("native code", "cargo", ["test", "--lib", "--locked", "--offline"], `${root}src-tauri`);
// --quick limits the run to logic and native code.
const quick = process.argv.includes("--quick");
if (!quick) {
  run("both windows", process.execPath, ["--run", "test:ui"]);
}
// Host primitives use disposable credentials, invalid fixture keys and, on Mac, a
// disposable aggregate microphone that is unplugged mid-capture: no saved key,
// paste, or billable provider request. The microphone probe needs the terminal's
// microphone permission.
if (process.argv.includes("--native-probes")) {
  const hostCredential = {
    darwin: [
      "credentials::tests::macos_keychain_lifecycle",
      "audio_capture::macos::tests::macos_native_capture_device_lifecycle",
    ],
    win32: ["credentials::tests::windows_credential_restart_probe"],
  }[process.platform] ?? [];
  run("host primitive probes", "cargo", [
    "test", "--lib", "--locked", "--offline", "--", "--ignored", "--exact", ...hostCredential,
    "openai::tests::openai_rejects_invalid_fixture_key",
    "transcription::tests::openai_rejects_invalid_transcription_key",
  ], `${root}src-tauri`);
}
if (!quick) {
  const python = process.env.YAPYAP_PYTHON ?? (process.platform === "win32" ? "python" : "python3");
  run("privacy scanner regressions", python, ["scripts/test-audit-key-leaks.py"]);
  run("key-pattern audit", python, ["scripts/audit-key-leaks.py"]);
}
