import assert from "node:assert/strict";
import test from "node:test";
import { LiveTranscription, MAX_LIVE_QUEUE_BYTES } from "../src/liveTranscription.ts";
import { FakeClock, settle } from "./fakes.mjs";

function setup(
  overrides = {},
  profile = Promise.resolve("general"),
  engine = "today",
) {
  const calls = [];
  const clock = new FakeClock();
  let receive;
  const provider = {
    async start(id, events, kind, selectedEngine) {
      calls.push(["start", id, kind, selectedEngine]);
      receive = events;
    },
    async append(id, audio) { calls.push(["append", id, audio]); },
    async finish(id) { calls.push(["finish", id]); },
    async cancel(id) { calls.push(["cancel", id]); },
    async prewarm() {},
    ...overrides,
  };
  let changes = 0;
  const live = new LiveTranscription(
    provider,
    () => changes++,
    clock,
    profile,
    engine,
    () => "one",
  );
  return {
    live, calls, clock,
    changes: () => changes,
    names: () => calls.map(([name]) => name),
    event: (event) => receive({ streamId: "one", ...event }),
    from: (event) => receive(event),
  };
}

test("only completed words of a connection that ended properly are final", async () => {
  const s = setup();
  await settle();
  s.event({ kind: "ready", warm: true });
  s.event({ kind: "delta", itemId: "a", text: "Partial" });
  assert.equal(s.live.text, "Partial");
  let words;
  void s.live.finish(2500).then((text) => (words = text));
  await settle();
  assert.deepEqual(s.names(), ["start", "finish"]);
  s.event({ kind: "completed", itemId: "a", text: "Complete words." });
  await settle();
  assert.equal(words, undefined);
  s.event({ kind: "closed" });
  await settle();
  assert.equal(words, "Complete words.");
  assert.equal(s.live.over, true);
});

test("incomplete, failed or cancelled words are never returned", async () => {
  for (const [end, expected] of [
    [(s) => s.event({ kind: "closed" }), "live_incomplete"],
    [(s) => s.event({ kind: "error", code: "live_disconnected" }), "live_disconnected"],
    [(s) => s.live.cancel(), "live_cancelled"],
    [(s) => s.live.fail("live_audio_invalid"), "live_audio_invalid"],
  ]) {
    const s = setup();
    await settle();
    s.event({ kind: "delta", itemId: "a", text: "Partial" });
    const finished = assert.rejects(s.live.finish(2500), (code) => code === expected);
    await settle();
    end(s);
    await finished;
    await assert.rejects(s.live.finish(2500), (code) => code === expected, "and not later either");
  }
});

test("a connection that closes while someone still talks has failed", async () => {
  const s = setup();
  await settle();
  s.event({ kind: "completed", itemId: "a", text: "Only the start." });
  s.event({ kind: "closed" });
  assert.equal(s.live.state, "failed");
  await assert.rejects(s.live.finish(2500), (code) => code === "live_disconnected");
});

test("completed words replace the ones that came in one by one", async () => {
  const s = setup();
  await settle();
  s.event({ kind: "delta", itemId: "a", text: "你好 " });
  s.event({ kind: "delta", itemId: "a", text: "wurld" });
  assert.equal(s.live.text, "你好 wurld");
  s.event({ kind: "completed", itemId: "a", text: "你好 world!" });
  s.event({ kind: "delta", itemId: "a", text: "late" });
  s.event({ kind: "delta", itemId: "b", text: "Next" });
  assert.equal(s.live.text, "你好 world!\nNext");
});

test("everything said is handed over before finishing, also what came in while connecting", async () => {
  let connect;
  const s = setup({
    start: () => new Promise((resolve) => (connect = resolve)),
  });
  s.live.push(new Uint8Array(12_000));
  const finished = s.live.finish(2500).catch(() => {});
  await settle();
  assert.deepEqual(s.calls, []);
  connect();
  await settle();
  assert.deepEqual(s.names(), ["append", "append", "finish"]);
  assert.deepEqual(s.calls.slice(0, 2).map((call) => call[2].length), [9600, 2400]);
  s.live.push(new Uint8Array(10));
  await settle();
  assert.equal(s.names().at(-1), "finish", "nothing is added afterwards");
  s.live.cancel();
  await finished;
});

test("audio pushed while the last piece is being sent isn't forgotten", async () => {
  const sent = [];
  const s = setup({
    async append(_id, audio) {
      sent.push(audio.length);
      if (sent.length === 1) s.live.push(new Uint8Array(3));
    },
  });
  s.live.push(new Uint8Array(1));
  await settle();
  assert.deepEqual(sent, [1, 3]);
});

test("a connection that never opens doesn't collect sound without end", async () => {
  let connect;
  const s = setup({ start: () => new Promise((resolve) => (connect = resolve)) });
  await settle();
  for (let i = 0; i <= MAX_LIVE_QUEUE_BYTES / 8000; i++) s.live.push(new Uint8Array(8000));
  assert.equal(s.live.state, "failed");
  assert.equal(s.live.errorCode, "live_backlog");
  connect();
  await settle();
  assert.deepEqual(s.names(), ["cancel"], "nothing is sent, and it is closed once it opened");
});

test("silence from the connection counts from the last sign of life", async () => {
  const s = setup();
  await settle();
  const finished = assert.rejects(s.live.finish(2500), (code) => code === "live_timeout");
  await s.clock.advance(2400);
  s.event({ kind: "delta", itemId: "a", text: "Still here" });
  await s.clock.advance(2400);
  assert.equal(s.live.state, "finishing");
  await s.clock.advance(200);
  await finished;
  assert.equal(s.names().at(-1), "cancel");
});

test("empty deltas are ignored and cannot extend the quiet timer", async () => {
  const s = setup();
  await settle();
  const finished = assert.rejects(s.live.finish(2500), (code) => code === "live_timeout");
  await s.clock.advance(2000);
  s.event({ kind: "delta", itemId: "a", text: "" });
  await s.clock.advance(600);
  await finished;
  assert.equal(s.names().at(-1), "cancel");
});

test("late or foreign events change nothing", async () => {
  const s = setup();
  await settle();
  s.from({ streamId: "another", kind: "delta", itemId: "a", text: "Not mine" });
  assert.equal(s.live.text, "");
  s.live.cancel();
  const before = s.changes();
  s.event({ kind: "delta", itemId: "a", text: "Too late" });
  s.event({ kind: "error", code: "live_disconnected" });
  assert.equal(s.live.text, "");
  assert.equal(s.live.state, "cancelled");
  assert.equal(s.changes(), before);
});

test("endless text is cut off", async () => {
  const s = setup();
  await settle();
  s.event({ kind: "delta", itemId: "a", text: "x".repeat(600_000) });
  assert.equal(s.live.errorCode, "live_response_too_large");
  assert.equal(s.live.text.length, 512 * 1024);
});

test("a connection that can't be opened fails with its reason", async () => {
  const s = setup({ async start() { throw "live_unauthorized"; } });
  await settle();
  assert.equal(s.live.errorCode, "live_unauthorized");
});

test("how quickly it started is measured from the key press", async () => {
  const s = setup();
  await settle();
  s.clock.time += 150;
  s.event({ kind: "ready", warm: true });
  s.clock.time += 450;
  s.event({ kind: "delta", itemId: "a", text: " " });
  assert.equal(s.live.startup.firstWords, null, "blanks aren't words");
  s.event({ kind: "delta", itemId: "a", text: "Hi" });
  assert.deepEqual(s.live.startup, { connected: 150, warm: true, firstWords: 600 });
});

test("cancelling or failing before the app profile arrives never starts a live session", async () => {
  for (const stop of [(live) => live.cancel(), (live) => live.fail("live_audio_invalid")]) {
    const profile = Promise.withResolvers();
    const s = setup({}, profile.promise);
    s.live.push(new Uint8Array(100));
    stop(s.live);
    profile.resolve("assistant");
    await settle();
    assert.deepEqual(s.calls, []);
  }
});

test("finishing before the app profile arrives still sends queued audio and returns words", async () => {
  const profile = Promise.withResolvers();
  const s = setup({}, profile.promise);
  s.live.push(new Uint8Array(100));
  let words;
  const done = s.live.finish(2500).then((text) => (words = text));
  await settle();
  assert.deepEqual(s.calls, []);
  profile.resolve("assistant");
  await settle();
  assert.deepEqual(s.names(), ["start", "append", "finish"]);
  assert.equal(s.calls[0][2], "assistant");
  s.event({ kind: "completed", itemId: "a", text: "Hello." });
  s.event({ kind: "closed" });
  await done;
  assert.equal(words, "Hello.");
});

test("passes the selected engine through to provider.start", async () => {
  for (const engine of ["today", "realtime-mini", "realtime"]) {
    const s = setup({}, Promise.resolve("code"), engine);
    await settle();
    assert.deepEqual(s.calls, [["start", "one", "code", engine]]);
  }
});
