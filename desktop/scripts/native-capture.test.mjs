import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { microphoneErrorMessage } from "../src/audioCapture.ts";
import { NativePcmRecorder } from "../src/nativeCapture.ts";

function wavBytes() {
  const bytes = new Uint8Array(48);
  bytes.set([82, 73, 70, 70], 0);
  return bytes;
}

function fakeTransport({ startError, sampleRate = 48_000, frameCount = 4 } = {}) {
  const calls = { starts: [], stops: 0, pulls: [], releases: 0 };
  const live = [];
  let emit = () => {};
  let flushOnStop = true;
  const transport = {
    calls,
    emit: (event) => emit(event),
    queueLive(...chunks) { live.push(...chunks); },
    keepFlush() { flushOnStop = false; },
    async start(deviceName, onEvent) {
      calls.starts.push(deviceName);
      if (startError) throw startError;
      emit = onEvent;
      return { sampleRate, channelCount: 2, deviceName: deviceName || "MacBook Pro Microphone" };
    },
    async stop() {
      calls.stops += 1;
      if (flushOnStop) emit({ type: "flushed", callbacks: 3 });
      return { callbacks: 3, frameCount, sampleRate };
    },
    async pullLive(flush) {
      calls.pulls.push(Boolean(flush));
      return live.shift() ?? new Uint8Array();
    },
    async wav() { return wavBytes(); },
    async release() { calls.releases += 1; },
  };
  return transport;
}

async function settle() {
  for (let step = 0; step < 4; step += 1) await Promise.resolve();
}

test("native capture forwards levels and live slices without retaining samples", async () => {
  const transport = fakeTransport();
  transport.queueLive(Uint8Array.of(1, 2), Uint8Array.of(3, 4));
  const levels = [], live = [];
  const recorder = new NativePcmRecorder(() => {}, () => {}, (rms) => levels.push(rms),
    (bytes) => live.push([...bytes]), transport);
  assert.match(await recorder.start(""), /MacBook Pro Microphone at 48,000 Hz/);
  assert.deepEqual(transport.calls.starts, [""]);
  await settle();
  transport.emit({ type: "level", rms: 0.5 });
  await settle();
  const recording = await recorder.stop();
  transport.emit({ type: "level", rms: 0.9 });
  await settle();
  assert.deepEqual(live, [[1, 2], [3, 4]]);
  assert.deepEqual(recording.samples, []);
  assert.equal(recording.frameCount, 4);
  assert.equal(recording.sampleRate, 48_000);
  assert.equal(recording.workletProcessCalls, 3);
  assert.equal(recording.workletInputChannels, 2);
  assert.equal(recording.encodedWav?.type, "audio/wav");
  assert.deepEqual([...(new Uint8Array(await recording.encodedWav.arrayBuffer()))].slice(0, 4), [82, 73, 70, 70]);
  assert.ok(levels.some((level) => level > 0.4));
  assert.equal(recorder.hasPlayableRecording, true);
  assert.ok(transport.calls.pulls.includes(true));
  await assert.rejects(recorder.start(""), /Clear the previous recording/);
  recorder.clear();
  assert.equal(recorder.hasRecording, false);
  assert.equal(transport.calls.releases, 1);
});

test("audio that arrives before native start resolves is pulled for live upload", async () => {
  const transport = fakeTransport();
  const realStart = transport.start;
  transport.start = async (deviceName, onEvent) => {
    const started = await realStart(deviceName, onEvent);
    onEvent({ type: "level", rms: 0.2 });
    return started;
  };
  transport.queueLive(Uint8Array.of(9, 8, 7, 6));
  const levels = [], live = [];
  const recorder = new NativePcmRecorder(() => {}, () => {}, (rms) => levels.push(rms),
    (bytes) => live.push(bytes.byteLength), transport);
  await recorder.start("");
  await settle();
  assert.deepEqual(live, [4]);
  assert.ok(levels.includes(0.2));
  await recorder.stop();
});

test("device loss stops native capture and reports the retained audio", async () => {
  const transport = fakeTransport({ frameCount: 2 });
  let reported;
  const stopped = new Promise((resolve) => { reported = resolve; });
  const recorder = new NativePcmRecorder((recording, message) => reported({ recording, message }),
    () => {}, () => {}, undefined, transport);
  await recorder.start("");
  transport.emit({ type: "ended" });
  const { recording, message } = await stopped;
  assert.match(message, /disconnected/);
  assert.equal(recording.frameCount, 2);
  assert.equal(recording.trackState, "ended");
  assert.equal(recording.samples.length, 0);
  assert.equal(transport.calls.stops, 1);
  assert.equal(recorder.isRecording, false);
});

test("reaching the size limit says so instead of reporting a disconnect", async () => {
  const transport = fakeTransport({ frameCount: 2 });
  let reported;
  const stopped = new Promise((resolve) => { reported = resolve; });
  const recorder = new NativePcmRecorder((recording, message) => reported({ recording, message }),
    () => {}, () => {}, undefined, transport);
  await recorder.start("");
  transport.emit({ type: "ended", reason: "limit" });
  const { recording, message } = await stopped;
  assert.match(message, /maximum length/);
  assert.doesNotMatch(message, /disconnected/);
  assert.equal(recording.frameCount, 2);
});

test("native failures map to the shared microphone messages", async () => {
  for (const [code, pattern] of [
    ["microphone_denied", /denied/i],
    ["microphone_device_missing", /no longer available/],
    ["microphone_unavailable", /No microphone input/],
    ["microphone_start_failed", /could not be opened/],
  ]) {
    const recorder = new NativePcmRecorder(() => {}, () => {}, () => {}, undefined,
      fakeTransport({ startError: code }));
    const error = await recorder.start("").catch((failure) => failure);
    assert.match(microphoneErrorMessage(error), pattern);
    assert.equal(recorder.isRecording, false);
  }
});

test("a selected WebView device is opened by its label and a missing one is refused", async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, "navigator");
  Object.defineProperty(globalThis, "navigator", { configurable: true, value: { mediaDevices: {
    enumerateDevices: async () => [
      { kind: "audioinput", deviceId: "usb-id", label: "USB Mic Pro (0d8c:0014)" },
      { kind: "videoinput", deviceId: "camera", label: "Camera" },
    ],
  } } });
  try {
    const transport = fakeTransport();
    const recorder = new NativePcmRecorder(() => {}, () => {}, () => {}, undefined, transport);
    await recorder.start("usb-id");
    assert.deepEqual(transport.calls.starts, ["USB Mic Pro (0d8c:0014)"]);
    assert.equal(recorder.activeDeviceId, "usb-id");
    await recorder.stop();
    recorder.clear();
    const error = await recorder.start("camera").catch((failure) => failure);
    assert.match(microphoneErrorMessage(error), /no longer available/);
  } finally {
    if (previous) Object.defineProperty(globalThis, "navigator", previous); else delete globalThis.navigator;
  }
});

test("cancelled startup releases the native capture that opened late", async () => {
  const transport = fakeTransport();
  let release;
  let entered;
  const opened = new Promise((resolve) => { release = resolve; });
  const started = new Promise((resolve) => { entered = resolve; });
  const start = transport.start;
  transport.start = async (...args) => { entered(); await opened; return start(...args); };
  const recorder = new NativePcmRecorder(() => {}, () => {}, () => {}, undefined, transport);
  const pending = recorder.start("");
  await started;
  recorder.cancelStartup();
  release();
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(transport.calls.stops, 1);
  assert.equal(transport.calls.releases, 1);
  assert.equal(recorder.isRecording, false);
});

test("stop finishes after a bounded wait when the flush marker never arrives", async () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const transport = fakeTransport();
    transport.keepFlush();
    const recorder = new NativePcmRecorder(() => {}, () => {}, () => {}, undefined, transport);
    await recorder.start("");
    const stopped = recorder.stop();
    assert.equal(recorder.isStopping, true);
    await Promise.resolve();
    await Promise.resolve();
    mock.timers.tick(1500);
    const recording = await stopped;
    assert.equal(recording.frameCount, 4);
    assert.equal(recorder.isStopping, false);
  } finally {
    mock.timers.reset();
  }
});

test("an unusable live slice reports the live error and leaves capture running", async () => {
  const transport = fakeTransport();
  transport.pullLive = async () => { throw "live_audio_invalid"; };
  const errors = [];
  const recorder = new NativePcmRecorder(() => {}, () => {}, () => {}, undefined, transport,
    (code) => errors.push(code));
  await recorder.start("");
  transport.emit({ type: "level", rms: 0.1 });
  await settle();
  assert.deepEqual(errors, ["live_audio_invalid"]);
  assert.equal(recorder.isRecording, true);
  await recorder.stop();
});
