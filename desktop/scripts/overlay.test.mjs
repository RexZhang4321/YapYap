import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { overlayView } from "../src/overlayView.ts";
import {
  bounded,
  head,
  MAX_OVERLAY_TEXT,
  nothingShown,
  OverlayController,
  OverlayReceiver,
  tail,
} from "../src/overlayState.ts";
import { settle } from "./fakes.mjs";

const show = (phase, text = "") => ({ ...nothingShown, phase, text });

test("updates go out one at a time, and only the newest of those that waited", async () => {
  const sent = [];
  let done;
  const overlay = new OverlayController(
    async () => ({ epoch: 3, revision: 10 }),
    (snapshot) => {
      sent.push(snapshot);
      return sent.length === 1 ? new Promise((resolve) => (done = resolve)) : Promise.resolve();
    },
  );
  overlay.update(show("listening"));
  await settle();
  overlay.update(show("listening", "One"));
  overlay.update(show("listening", "One two"));
  overlay.update(show("hidden"));
  assert.equal(sent.length, 1);
  done();
  await settle();
  assert.deepEqual(
    sent.map(({ epoch, revision, phase }) => [epoch, revision, phase]),
    [[3, 11, "listening"], [3, 12, "hidden"]],
  );
  overlay.update(show("hidden"));
  await settle();
  assert.equal(sent.length, 2, "the same thing isn't sent twice");
});

test("after a failure the next update is sent, even if it looks the same", async () => {
  let fails = 1;
  let failures = 0;
  const sent = [];
  const overlay = new OverlayController(
    async () => ({ epoch: 1, revision: 0 }),
    async (snapshot) => {
      if (fails-- > 0) throw "overlay_unavailable";
      sent.push(snapshot.phase);
    },
    () => failures++,
  );
  overlay.update(show("hidden"));
  await settle();
  overlay.update(show("hidden"));
  await settle();
  assert.deepEqual(sent, ["hidden"]);
  assert.equal(failures, 1);
});

test("the overlay ignores what is old, repeated or malformed", () => {
  const receiver = new OverlayReceiver();
  const snapshot = (epoch, revision, changes) => ({ epoch, revision, ...nothingShown, ...changes });
  assert.equal(receiver.accept(snapshot(1, 5)), true);
  assert.equal(receiver.accept(snapshot(1, 5)), false);
  assert.equal(receiver.accept(snapshot(1, 4)), false);
  assert.equal(receiver.accept(snapshot(2, 0)), true, "the main window started again");
  assert.equal(receiver.accept(snapshot(1, 99)), false);
  for (const wrong of [{ phase: "dancing" }, { tone: "loud" }, { text: null }, { keys: "F8" }])
    assert.equal(receiver.accept(snapshot(3, 1, wrong)), false);
  assert.equal(receiver.accept(snapshot(3, 1.5)), false);
});

test("everything sent fits what native code accepts", () => {
  const rust = readFileSync(new URL("../src-tauri/src/overlay.rs", import.meta.url), "utf8");
  const limit = (name) => Number(rust.match(new RegExp(`const ${name}: usize = (\\d+);`))[1]);
  assert.equal(limit("MAX_TEXT"), MAX_OVERLAY_TEXT);
  const long = "😀x".repeat(3000);
  const sent = bounded({
    phase: "notice",
    text: long,
    hint: long,
    keys: Array(20).fill(long),
    tone: "warn",
    learned: { heard: long, meant: long },
  });
  assert.ok(sent.text.length <= limit("MAX_TEXT"));
  assert.ok(sent.hint.length <= limit("MAX_HINT"));
  assert.ok(sent.keys.length <= limit("MAX_KEYS"));
  assert.ok(sent.keys.every((key) => key.length <= limit("MAX_KEY")));
  assert.ok(sent.learned.heard.length <= limit("MAX_LEARNED"));
  assert.ok(sent.learned.meant.length <= limit("MAX_LEARNED"));
  for (const text of [sent.text, sent.hint, ...sent.keys, sent.learned.heard])
    assert.equal(text.isWellFormed(), true, "no emoji is cut in half");
});

test("long text keeps its newest words, starting at the same place for a while", () => {
  assert.equal(tail("short", 10), "short");
  assert.equal(head("short", 10), "short");
  const words = Array.from({ length: 400 }, (_, i) => `w${i}`).join(" ");
  const first = tail(words, 100);
  assert.ok(words.endsWith(first) && first.length <= 100);
  assert.equal(tail(`${words} a`, 100), `${first} a`, "one more word doesn't shift the rest");
});

function dictations(changes) {
  return {
    recording: null,
    processing: null,
    notice: null,
    pastingAgain: false,
    doneUntil: 0,
    clock: { now: () => 10_000 },
    waited: () => 0,
    ...changes,
  };
}

test("a recording comes before anything else, then unfinished work, then notices", () => {
  const recording = { heard: "Hello", pressedAt: 5000 };
  const processing = { heard: "Earlier words", heardWhenStopped: "Earlier" };
  const notice = { text: "Nowhere to paste that.", hint: "Then press", keys: true, tone: "warn" };
  const all = { recording, processing, notice, doneUntil: 11_000 };
  const view = (changes, words = true) =>
    overlayView(dictations(changes), words, ["Ctrl", "F8"]);
  assert.deepEqual([view(all).phase, view(all).text], ["listening", "Hello"]);
  assert.equal(view(all, false).text, "", "live words can be switched off");
  const working = view({ ...all, recording: null });
  assert.deepEqual([working.phase, working.text], ["working", "Earlier"], "late words don't resize it");
  const read = view({ ...all, recording: null, processing: null });
  assert.deepEqual([read.phase, read.keys], ["notice", ["Ctrl", "F8"]]);
  assert.equal(view({ doneUntil: 11_000 }).phase, "done");
  assert.equal(view({ doneUntil: 9000 }).phase, "hidden");
  assert.equal(view({ pastingAgain: true }).phase, "working");
});
