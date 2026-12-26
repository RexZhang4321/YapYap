// The front end and native code are checked separately. These tests check that
// they talk about the same things.
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";
import {
  keptNotice,
  keyMessage,
  microphoneNotice,
  pasteTestResult,
  refusedNotice,
  troubleFor,
  troubleNext,
} from "../src/messages.ts";

const native = new URL("../src-tauri/src/", import.meta.url);
const read = (path) => readFileSync(new URL(path, native), "utf8");
const rust = readdirSync(native, { recursive: true })
  .filter((name) => name.endsWith(".rs"))
  .map((name) => read(name.replaceAll("\\", "/")))
  .join("\n");
const page = ["native.ts", "overlay.ts"]
  .map((name) => readFileSync(new URL(`../src/${name}`, import.meta.url), "utf8"))
  .join("\n");
const all = (text, pattern) => [...new Set([...text.matchAll(pattern)].map((match) => match[1]))].sort();
const codes = (...prefixes) =>
  all(rust, new RegExp(`"((?:${prefixes.join("|")})_[a-z0-9_]+)"`, "g"));

test("every command the windows use exists, and none is left over", () => {
  const [, handler] = read("lib.rs").match(/generate_handler!\[([^\]]+)\]/);
  const offered = handler.split(",").map((path) => path.trim().split("::").at(-1)).filter(Boolean);
  const used = all(page, /invoke(?:<[^(]*>)?\(\s*"([a-z_]+)"/g);
  assert.deepEqual(used, offered.sort());
});

test("the dev build has its own name, key and data", () => {
  const config = (name) =>
    JSON.parse(readFileSync(new URL(`../src-tauri/${name}`, import.meta.url), "utf8"));
  const [released, dev] = [config("tauri.conf.json"), config("tauri.dev.conf.json")];
  for (const name of ["productName", "mainBinaryName", "identifier"]) {
    assert.ok(dev[name]);
    assert.notEqual(dev[name], released[name]);
  }
  assert.deepEqual(dev.build.features, ["dev-build"]);
  assert.match(dev.build.beforeBuildCommand, / --mode dev-build$/);
  assert.deepEqual(
    all(read("lib.rs"), /macro_rules! app_name \{\s*\(\) => \{\s*"([^"]+)"/g),
    [released.productName, dev.productName],
  );
  assert.deepEqual(
    all(read("credentials.rs"), /const TARGET: &str = "([^"]+)"/g),
    [released, dev].map((app) => `${app.identifier}/openai-api-key`).sort(),
  );
  // The search for leaked keys has to know both.
  const audit = readFileSync(new URL("./audit-key-leaks.py", import.meta.url), "utf8");
  assert.ok(audit.includes(`APPS = ("${released.identifier}", "${dev.identifier}")`));
});

test("every event a window listens to is sent", () => {
  const app = readFileSync(new URL("../src/app.ts", import.meta.url), "utf8");
  const heard = [
    ...all(app, /native\.on<[^(]*>\("([a-z-]+)"/g),
    ...all(page, /listen<[^(]*>\("([a-z-]+)"/g),
  ];
  assert.equal(heard.length, 5);
  for (const event of heard) assert.ok(rust.includes(`"${event}"`), event);
});

test("every reason not to paste has its own sentence, or is rare enough for the general one", () => {
  const rare = [
    "insertion_app_unavailable",
    "insertion_destination_lost",
    "insertion_state_unavailable",
    "insertion_text_invalid",
    "insertion_unavailable",
  ];
  const pasted = ["insertion_pasted", "insertion_pasted_clipboard_lost"];
  const general = refusedNotice("private-marker", "id").text;
  assert.equal(general, "Couldn't paste that.");
  const found = codes("insertion");
  assert.ok(found.length > 10);
  for (const code of found) {
    if (pasted.includes(code)) continue;
    assert.equal(refusedNotice(code, "id").text === general, rare.includes(code), code);
    assert.equal(refusedNotice(code, "id").again, "id");
  }
  assert.match(pasteTestResult(null), /^It works/);
  assert.equal(pasteTestResult("insertion_unavailable"), general);
});

test("every way a microphone can fail has a sentence", () => {
  const general = microphoneNotice("private-marker").text;
  const found = codes("microphone");
  assert.ok(found.includes("microphone_denied"));
  const own = found.filter((code) => microphoneNotice(code).text !== general);
  assert.deepEqual(own, ["microphone_denied", "microphone_device_missing", "microphone_unavailable"]);
});

test("every failure to get words says what would help", () => {
  const fixes = {};
  for (const code of codes("key", "credential", "validation", "transcription", "live"))
    (fixes[troubleFor(code).fix] ??= []).push(code);
  const has = (fix, ...wanted) => {
    for (const code of wanted) assert.ok(fixes[fix].includes(code), `${code}: ${fix}`);
  };
  has("key", "key_missing", "credential_invalid", "transcription_unauthorized", "live_unauthorized", "transcription_forbidden", "live_model_unavailable");
  has("unlock", "credential_access_denied", "credential_read_failed");
  has("billing", "transcription_rate_limited", "live_rate_limited");
  has("again", "validation_network_failed", "validation_timeout", "live_disconnected", "transcription_empty");
  assert.deepEqual(fixes.none, ["transcription_audio_too_large"]);

  // These say nothing a user could act on, so they share a sentence.
  const general = troubleFor("private-marker").say;
  const vague = Object.values(fixes).flat().filter((code) => troubleFor(code).say === general);
  assert.deepEqual(vague.sort(), [
    "live_operation_failed",
    "live_redirect",
    "live_request_rejected",
    "live_view_closed",
    "transcription_audio_invalid",
    "transcription_operation_failed",
    "transcription_redirect",
    "transcription_response_invalid",
    "transcription_response_too_large",
    "transcription_unexpected_response",
    "validation_redirect",
    "validation_unexpected_response",
  ]);
});

test("a code never reaches the user, not even an unknown one", () => {
  const known = codes("insertion", "microphone", "key", "credential", "validation", "transcription", "live");
  for (const code of [...known, "private-marker", "__proto__", "constructor", ""])
    for (const text of [
      refusedNotice(code, "id").text,
      microphoneNotice(code).text,
      keptNotice(code).text,
      troubleNext(troubleFor(code), 2),
      keyMessage(code),
      pasteTestResult(code),
    ]) {
      assert.equal(typeof text, "string");
      assert.ok(text.length > 10 && !/_|private-marker|undefined/.test(text), `${code}: ${text}`);
    }
});

test("several kept recordings are spoken about as several", () => {
  assert.equal(
    troubleNext(troubleFor("transcription_unauthorized"), 1),
    "Your recording is safe. Add a working key and YapYap will finish it.",
  );
  assert.equal(
    troubleNext(troubleFor("transcription_unauthorized"), 3),
    "Your 3 recordings are safe. Add a working key and YapYap will finish them.",
  );
});
