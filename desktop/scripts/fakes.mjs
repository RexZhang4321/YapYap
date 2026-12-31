// Stand-ins shared by the tests: time that only passes when told to, and
// native code that reaches no microphone, OpenAI account or clipboard.
import * as platform from "#platform";
import { App } from "../src/app.ts";
import { earlierUseKey, preferencesKey } from "../src/preferences.ts";

/** Lets everything happen that isn't waiting for time to pass. */
export async function settle() {
  for (let i = 0; i < 4; i++)
    await new Promise((resolve) => setImmediate(resolve));
}

export class FakeClock {
  time = 5000;
  timers = [];
  now = () => this.time;
  after = (ms, run) => {
    const timer = { at: this.time + ms, run };
    this.timers.push(timer);
    return () => {
      this.timers = this.timers.filter((other) => other !== timer);
    };
  };
  async advance(ms) {
    const end = this.time + ms;
    await settle();
    for (;;) {
      const [next] = this.timers
        .filter((timer) => timer.at <= end)
        .sort((a, b) => a.at - b.at);
      if (!next) break;
      this.time = Math.max(this.time, next.at);
      this.timers = this.timers.filter((timer) => timer !== next);
      next.run();
      await settle();
    }
    this.time = end;
    await settle();
  }
}

/** A minimal WAV file. */
export const wav = () =>
  Uint8Array.from([0x52, 0x49, 0x46, 0x46, ...new Array(60).fill(1)]);

/** How loud things are, as RMS. */
export const speech = 0.1;
export const room = 0.001;

/**
 * Native code for `App`. `reply` changes what a command answers, `fail` makes
 * it reject with a code, and `calls` lists what was asked.
 */
export function fakeNative(clock) {
  const native = {
    key: "saved",
    system: {
      microphone: "ready",
      typing: "ready",
      typingSetting: platform.asksToType ? "accessibility" : null,
      opensAtLogin: false,
    },
    /** What the live connection and the full recording are understood as. */
    said: "Let's meet at ten.",
    realtimeSaid: undefined,
    recorded: "Let's meet at ten.",
    vocabulary: {
      appContext: true,
      screenWords: true,
      learnCorrections: true,
      terms: [],
      corrections: [],
    },
    screenWordsReport: null,
    calls: [],
    pasted: [],
    copied: [],
    overlays: [],
    unfinished: [],
    shortcuts: new Map(),
    streams: new Map(),
    streamEngines: new Map(),
    microphone: null,
    listeners: new Map(),
  };

  const replies = {
    "capture.start"(microphone, receive) {
      native.microphone = { receive, frames: 0, name: microphone };
      return { deviceName: microphone || "Built-in microphone" };
    },
    "capture.stop"() {
      if (!native.microphone) throw "microphone_not_recording";
      const { receive, frames } = native.microphone;
      setImmediate(() => receive({ type: "flushed" }));
      return { frameCount: frames, sampleRate: 48_000 };
    },
    "capture.pullLive": () => new Uint8Array([1, 2]),
    "capture.wav": wav,
    "capture.release"() {
      native.microphone = null;
    },
    "live.start"(id, receive, _profile, engine = "today") {
      native.streams.set(id, receive);
      native.streamEngines.set(id, engine);
      setImmediate(() => receive({ streamId: id, kind: "ready", warm: true }));
    },
    "live.append": () => {},
    "live.finish": (id) => native.finishWords(id),
    "live.cancel"(id) {
      native.streams.delete(id);
      native.streamEngines.delete(id);
    },
    "live.prewarm": () => {},
    transcribe: () => native.recorded,
    tidy: (text) => text,
    personalize: (text) => text,
    appProfile: () => "general",
    readScreenWords: () => {},
    forgetScreenWords: () => {},
    rememberPlace: () => {},
    forgetPlace: () => {},
    paste(_id, text) {
      native.pasted.push(text);
      return { pasteAttempted: true, pasteSent: true, message: "insertion_pasted" };
    },
    watchCorrections: () => {},
    setUnfinishedWork: (active) => void native.unfinished.push(active),
    hasKey() {
      if (native.key === "locked") throw "credential_access_denied";
      if (native.key === "unreadable") throw "credential_unavailable";
      return native.key !== "missing";
    },
    saveKey() {
      native.key = "saved";
      return "working";
    },
    removeKey() {
      native.key = "missing";
    },
    checkKey: () => {},
    unlockKey() {
      native.key = "saved";
      return true;
    },
    systemStatus: () => ({ ...native.system }),
    requestAccess: () => "ready",
    openPage: () => {},
    setOpenAtLogin: (enabled) => enabled,
    microphones: () => ({
      default: "Built-in microphone",
      names: ["Built-in microphone", "Desk microphone"],
    }),
    copy: (text) => void native.copied.push(text),
    saveRecording: () => "recording.wav",
    vocabulary: () => structuredClone(native.vocabulary),
    saveVocabulary(data) {
      native.vocabulary = structuredClone(data);
      return data;
    },
    forgetLearned: () => native.vocabulary,
    lastScreenWords: () => structuredClone(native.screenWordsReport),
    claimOverlay: () => ({ epoch: 1, revision: 0 }),
    updateOverlay: (snapshot) => void native.overlays.push(snapshot),
    register(shortcut, handler) {
      if (native.shortcuts.has(shortcut)) throw "shortcut_taken";
      native.shortcuts.set(shortcut, handler);
    },
    unregister(shortcuts) {
      for (const shortcut of shortcuts) native.shortcuts.delete(shortcut);
    },
    updateStatus: () => ({ state: "idle" }),
    checkForUpdates: () => ({ state: "latest" }),
    restartToUpdate: () => {},
    version: () => "0.3.0",
    ready: () => {},
    on(event, handler) {
      native.listeners.set(event, handler);
      return () => native.listeners.delete(event);
    },
  };
  const command =
    (name) =>
    async (...args) => {
      native.calls.push({ name, args, at: clock.now() });
      return replies[name](...args);
    };

  native.reply = (name, reply) => {
    replies[name] = typeof reply === "function" ? reply : () => reply;
  };
  native.fail = (name, code) => {
    replies[name] = () => {
      throw code;
    };
  };
  /** Makes a command wait. Returns how to answer it, or fail it with a code. */
  native.hold = (name) => {
    const { promise, resolve, reject } = Promise.withResolvers();
    promise.catch(() => {});
    replies[name] = () => promise;
    return { answer: resolve, fail: reject };
  };
  native.count = (name) =>
    native.calls.filter((call) => call.name === name).length;
  native.emit = (event, payload) => native.listeners.get(event)?.(payload);
  /** Sends the final words of a live connection. */
  native.finishWords = (id, text) => {
    const engine = native.streamEngines.get(id) ?? "today";
    const resolved =
      text !== undefined
        ? text
        : engine !== "today" && native.realtimeSaid !== undefined
          ? native.realtimeSaid
          : native.said;
    return setImmediate(() => {
      const receive = native.streams.get(id);
      receive?.({
        streamId: id,
        kind: "completed",
        itemId: engine === "today" ? "a" : "response",
        text: resolved,
      });
      receive?.({ streamId: id, kind: "closed" });
    });
  };

  native.capture = {
    start: command("capture.start"),
    stop: command("capture.stop"),
    pullLive: command("capture.pullLive"),
    wav: command("capture.wav"),
    release: command("capture.release"),
  };
  native.dictation = {
    live: {
      start: command("live.start"),
      append: command("live.append"),
      finish: command("live.finish"),
      cancel: command("live.cancel"),
      prewarm: command("live.prewarm"),
    },
  };
  const forDictation = [
    "transcribe",
    "tidy",
    "personalize",
    "appProfile",
    "readScreenWords",
    "forgetScreenWords",
    "rememberPlace",
    "forgetPlace",
    "paste",
    "watchCorrections",
    "setUnfinishedWork",
  ];
  for (const name of Object.keys(replies)) {
    if (forDictation.includes(name)) native.dictation[name] = command(name);
    else if (!name.includes(".")) native[name] = command(name);
  }
  return native;
}

/**
 * The whole app without its windows. By default someone who has used YapYap
 * before, with a saved key and every permission.
 */
export async function open({
  preferences = { welcomed: true },
  /** Version 0.2 was used for dictating. It stored no settings by itself. */
  earlier = false,
  dev = false,
  key = "saved",
  system = {},
  prepare = () => {},
} = {}) {
  const clock = new FakeClock();
  const native = fakeNative(clock);
  native.key = key;
  Object.assign(native.system, system);
  const stored = new Map(
    preferences && [[preferencesKey, JSON.stringify(preferences)]],
  );
  if (earlier) stored.set(earlierUseKey, "{}");
  const browser = {
    storage: {
      getItem: (name) => stored.get(name) ?? null,
      setItem: (name, value) => void stored.set(name, value),
    },
    front: false,
    typed: [],
    box: false,
    typeAtCursor(text) {
      if (browser.box) browser.typed.push(text);
      return browser.box;
    },
    inFront: () => browser.front,
    hidden: false,
    visible: () => !browser.hidden,
    microphoneName: async () => null,
  };
  prepare(native, browser);
  const app = new App(native, browser, clock, dev);
  const starting = app.start();
  await settle();

  const main = () =>
    [...native.shortcuts.keys()].find((name) => !name.endsWith("Escape"));
  const world = {
    app,
    clock,
    native,
    browser,
    starting,
    /** What was stored for next time. */
    get stored() {
      return JSON.parse(stored.get(preferencesKey) ?? "null");
    },
    get overlay() {
      return native.overlays.at(-1);
    },
    async press(shortcut = main()) {
      native.shortcuts.get(shortcut)?.(true);
      await settle();
    },
    async release(shortcut = main()) {
      native.shortcuts.get(shortcut)?.(false);
      await settle();
    },
    /** A press too short to be talking. */
    async tap() {
      await world.press();
      await clock.advance(100);
      await world.release();
    },
    /** The microphone hears something for a while. */
    async speak(seconds = 1, level = speech) {
      for (let i = 0; i < seconds * 20; i++) {
        clock.time += 50;
        if (!native.microphone) continue;
        native.microphone.frames += 2400;
        native.microphone.receive({ type: "level", rms: level });
      }
      await clock.advance(0);
    },
    /** Live words arrive. */
    async hears(text) {
      for (const [id, receive] of [...native.streams]
        .filter(([id]) => (native.streamEngines.get(id) ?? "today") === "today")
        .slice(-1))
        receive({ streamId: id, kind: "delta", itemId: "a", text });
      await settle();
    },
    /** Holds the shortcut, talks and lets go. */
    async talk(said = native.said, { seconds = 1, level = speech } = {}) {
      native.said = said;
      await world.press();
      await world.speak(seconds, level);
      await world.release();
    },
  };
  return world;
}
