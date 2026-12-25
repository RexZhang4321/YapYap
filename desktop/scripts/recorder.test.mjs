import assert from "node:assert/strict";
import test from "node:test";
import { Recorder } from "../src/recorder.ts";
import { FakeClock, fakeNative, settle, speech, wav } from "./fakes.mjs";

function setup() {
  const clock = new FakeClock();
  const native = fakeNative(clock);
  const heard = { levels: [], audio: [], gaps: [], ended: [] };
  const listener = {
    level: (rms) => heard.levels.push(rms),
    audio: (bytes) => heard.audio.push(bytes),
    gap: (code) => heard.gaps.push(code),
    ended: (reason) => heard.ended.push(reason),
  };
  const recorder = new Recorder(native.capture, clock);
  const names = () => native.calls.map((call) => call.name.replace("capture.", ""));
  /** The microphone hears `seconds` of speech. */
  const speak = (seconds) => {
    for (let i = 0; i < seconds * 20; i++) {
      native.microphone.frames += 2400;
      native.microphone.receive({ type: "level", rms: speech });
    }
  };
  return { clock, native, heard, listener, recorder, names, speak };
}

test("a recording returns its sound, length and loudness, and turns the microphone off", async () => {
  const { native, heard, listener, recorder, speak } = setup();
  const take = recorder.record("", listener);
  assert.equal(await take.opened, "Built-in microphone");
  speak(2);
  const recording = await take.stop();
  assert.equal(recording.seconds, 2);
  assert.equal(recording.levels.length, 40);
  assert.equal(take.peak, speech);
  assert.deepEqual(new Uint8Array(await recording.wav.arrayBuffer()), wav());
  assert.equal(native.microphone, null);
  assert.equal(heard.levels.length, 40);
  assert.equal(await take.stop(), recording, "stopping twice is the same recording");
  assert.equal(native.count("capture.stop"), 2, "once while starting up, once now");
});

test("sound from before the microphone reported ready reaches the live words", async () => {
  const { heard, listener, recorder } = setup();
  await recorder.record("", listener).opened;
  await settle();
  assert.equal(heard.audio.length, 1);
});

test("the last bit of sound is passed on before the recording is handed over", async () => {
  const { native, heard, listener, recorder } = setup();
  const take = recorder.record("", listener);
  await take.opened;
  await settle();
  const flushes = [];
  native.reply("capture.pullLive", (last) => {
    flushes.push(last);
    return new Uint8Array([last ? 9 : 1]);
  });
  native.microphone.frames = 2400;
  let handedOver = false;
  void take.handedOver.then(() => (handedOver = true));
  await settle();
  assert.equal(handedOver, false);
  await take.stop();
  assert.equal(handedOver, true);
  assert.equal(flushes.at(-1), true);
  assert.deepEqual([...heard.audio.at(-1)], [9]);
});

test("a second recording waits until the first one let go of the microphone", async () => {
  const { native, listener, recorder, names } = setup();
  const first = recorder.record("", listener);
  await first.opened;
  const release = native.hold("capture.release");
  first.cancel();
  const second = recorder.record("", listener);
  await settle();
  assert.equal(names().filter((name) => name === "start").length, 1);
  native.reply("capture.release", () => {});
  release.answer();
  await second.opened;
  assert.equal(names().filter((name) => name === "start").length, 2);
});

test("cancelling while the microphone is still opening turns it off right after", async () => {
  const { native, heard, listener, recorder } = setup();
  let open;
  native.reply("capture.start", (_name, receive) => {
    native.microphone = { receive, frames: 0 };
    return new Promise((resolve) => (open = () => resolve({ deviceName: "Slow" })));
  });
  const take = recorder.record("", listener);
  await settle();
  take.cancel();
  native.microphone.receive({ type: "level", rms: speech });
  open();
  await take.free;
  assert.equal(native.microphone, null);
  assert.equal(await take.stop(), null, "nothing was kept");
  assert.equal(native.count("capture.wav"), 0);
  assert.equal(heard.gaps.length, 0);
});

test("a microphone that doesn't open rejects, and the next recording still works", async () => {
  const { native, listener, recorder } = setup();
  native.fail("capture.start", "microphone_denied");
  const take = recorder.record("", listener);
  await assert.rejects(take.opened, (code) => code === "microphone_denied");
  assert.equal(await take.stop(), null);
  native.reply("capture.start", (_name, receive) => {
    native.microphone = { receive, frames: 0 };
    return { deviceName: "Back" };
  });
  assert.equal(await recorder.record("", listener).opened, "Back");
});

test("only a missing microphone is replaced by the default", async () => {
  const { native, listener, recorder } = setup();
  const asked = [];
  native.reply("capture.start", (name, receive) => {
    asked.push(name);
    if (name === "Headset") throw "microphone_device_missing";
    if (name === "Blocked") throw "microphone_denied";
    native.microphone = { receive, frames: 0 };
    return { deviceName: "Built-in microphone" };
  });
  const take = recorder.record("Headset", listener);
  assert.equal(await take.opened, "Built-in microphone");
  assert.deepEqual(asked, ["Headset", ""]);
  take.cancel();
  await assert.rejects(recorder.record("Blocked", listener).opened);
});

test("live audio that can't be read is reported once, and the recording goes on", async () => {
  const { native, heard, listener, recorder, speak } = setup();
  const take = recorder.record("", listener);
  await take.opened;
  native.fail("capture.pullLive", "live_audio_invalid");
  speak(1);
  await settle();
  assert.deepEqual(heard.gaps, ["live_audio_invalid"]);
  assert.notEqual(await take.stop(), null);
});

test("a disconnected microphone and a full recording are told apart", async () => {
  const { native, heard, listener, recorder } = setup();
  await recorder.record("", listener).opened;
  native.microphone.receive({ type: "ended" });
  native.microphone.receive({ type: "ended", reason: "limit" });
  assert.deepEqual(heard.ended, ["lost", "limit"]);
});

test("stopping doesn't wait forever for the last sound", async () => {
  const { clock, native, listener, recorder, speak } = setup();
  const take = recorder.record("", listener);
  await take.opened;
  speak(1);
  native.reply("capture.stop", { frameCount: 48_000, sampleRate: 48_000 });
  let recording;
  void take.stop().then((result) => (recording = result));
  await settle();
  assert.equal(recording, undefined);
  await clock.advance(1600);
  assert.equal(recording.seconds, 1);
});

test("an unplugged microphone that can't be stopped still leaves its recording", async () => {
  const { clock, native, listener, recorder, speak } = setup();
  const take = recorder.record("", listener);
  await take.opened;
  speak(3);
  native.fail("capture.stop", "microphone_unavailable");
  const stopping = take.stop();
  await clock.advance(1600);
  const recording = await stopping;
  assert.equal(recording.seconds, 3);
  assert.equal(recording.wav.type, "audio/wav");
});

test("nothing recorded, or something that isn't sound, is no recording", async () => {
  const { native, listener, recorder, speak } = setup();
  const empty = recorder.record("", listener);
  await empty.opened;
  assert.equal(await empty.stop(), null);
  native.reply("capture.wav", new Uint8Array(100));
  const odd = recorder.record("", listener);
  await odd.opened;
  speak(1);
  assert.equal(await odd.stop(), null);
});

test("a recording left open by a reload is closed first", async () => {
  const { listener, recorder, names } = setup();
  await recorder.record("", listener).opened;
  assert.deepEqual(names().slice(0, 3), ["stop", "release", "start"]);
});
