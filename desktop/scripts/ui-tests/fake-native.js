// Stands in for native code, so both windows run in an ordinary browser: for
// the UI tests, and to look at a change with `node scripts/ui-fixture.mjs`.
// Nothing here reaches a microphone, OpenAI, the clipboard or the disk.
(() => {
  const setup = {
    key: "saved",
    microphone: "ready",
    typing: "ready",
    setting: "accessibility",
    ...Object.fromEntries(new URLSearchParams(location.search)),
  };
  // Someone who has used YapYap before, unless ?new.
  const stored = "com.jingxuan-zhang.yapyap/preferences";
  if (!("new" in setup) && !localStorage.getItem(stored))
    localStorage.setItem(stored, JSON.stringify({ welcomed: true }));

  const callbacks = new Map();
  const listeners = new Map();
  const shortcuts = new Map();
  const held = new Map();
  let nextId = 0;
  let capture = null;
  let live = null;
  const streams = new Map();

  /** One second of a quiet 440 Hz tone, so there is something to play. */
  function tone() {
    const rate = 24_000;
    const wav = new DataView(new ArrayBuffer(44 + rate * 2));
    const text = (at, value) =>
      [...value].forEach((char, i) => wav.setUint8(at + i, char.charCodeAt(0)));
    text(0, "RIFF");
    wav.setUint32(4, 36 + rate * 2, true);
    text(8, "WAVEfmt ");
    wav.setUint32(16, 16, true);
    wav.setUint16(20, 1, true);
    wav.setUint16(22, 1, true);
    wav.setUint32(24, rate, true);
    wav.setUint32(28, rate * 2, true);
    wav.setUint16(32, 2, true);
    wav.setUint16(34, 16, true);
    text(36, "data");
    wav.setUint32(40, rate * 2, true);
    for (let i = 0; i < rate; i++)
      wav.setInt16(
        44 + i * 2,
        Math.sin((i * 440 * 2 * Math.PI) / rate) * 900,
        true,
      );
    return wav.buffer;
  }

  const later = (run) => setTimeout(run, 0);
  function turn(state, name) {
    const shortcut =
      name ?? fake.shortcuts.find((other) => !other.endsWith("Escape"));
    shortcuts.get(shortcut)?.onmessage({ shortcut, state });
  }
  const send = (event, streamId) => {
    const target = (streamId && streams.get(streamId)) || live;
    target?.events.onmessage({ streamId: target.streamId, ...event });
  };

  /** What each command answers. Throwing a code makes it fail with that code. */
  const answers = {
    has_api_key() {
      if (fake.key === "locked") throw "credential_access_denied";
      if (fake.key === "unreadable") throw "credential_unavailable";
      return fake.key !== "missing";
    },
    unlock_api_key() {
      fake.key = "saved";
      return true;
    },
    save_api_key() {
      fake.key = "saved";
      return "working";
    },
    delete_api_key() {
      fake.key = "missing";
    },
    validate_api_key: () => null,
    system_status: () => ({ ...fake.system }),
    request_access({ kind }) {
      if (fake.system[kind] === "ask") fake.system[kind] = "ready";
      return fake.system[kind];
    },
    set_open_at_login({ enabled }) {
      fake.system.opensAtLogin = enabled;
      return enabled;
    },
    list_microphones: () => ({ default: fake.names[0], names: fake.names }),

    start_native_capture({ deviceName, events }) {
      if (deviceName && !fake.names.includes(deviceName))
        throw "microphone_device_missing";
      capture = { events, levels: 0 };
      return {
        sampleRate: 48_000,
        channelCount: 1,
        deviceName: deviceName ?? fake.names[0],
      };
    },
    stop_native_capture() {
      if (!capture) throw "microphone_not_recording";
      const { events, levels } = capture;
      later(() => events.onmessage({ type: "flushed" }));
      return {
        callbacks: levels,
        frameCount: levels * 2400,
        sampleRate: 48_000,
      };
    },
    take_native_live_audio: () => new ArrayBuffer(0),
    native_capture_wav: tone,
    clear_native_capture() {
      capture = null;
    },
    download_recording: () => "C:\\Downloads\\YapYap recording.wav",

    start_live_stream({ streamId, events, engine = "live" }) {
      const entry = { streamId, events, engine };
      streams.set(streamId, entry);
      if (engine === "live" || !live) live = entry;
      later(() => events.onmessage({ streamId, kind: "ready", warm: true }));
    },
    finish_live_stream({ streamId } = {}) {
      const entry = (streamId && streams.get(streamId)) || live;
      if (!entry) return;
      later(() => {
        if (entry.engine !== "live" && fake.realtimeError) {
          entry.events.onmessage({
            streamId: entry.streamId,
            kind: "error",
            code: fake.realtimeError,
          });
          return;
        }
        const text =
          entry.engine !== "live" && fake.realtimeSaid !== null
            ? fake.realtimeSaid
            : fake.said;
        entry.events.onmessage({
          streamId: entry.streamId,
          kind: "completed",
          itemId: entry.engine === "live" ? "words" : "response",
          text,
        });
        entry.events.onmessage({ streamId: entry.streamId, kind: "closed" });
      });
    },
    cancel_live_stream({ streamId } = {}) {
      if (streamId) streams.delete(streamId);
    },
    transcribe_recording: () => fake.recorded,
    cleanup_transcript: ({ text }) => fake.tidied ?? text,
    personalize_transcript: ({ text }) => text,
    capture_dictation_context: () => "general",
    read_screen_words: () => {},
    forget_screen_words: () => {},
    last_screen_words: () => structuredClone(fake.screenWords),

    insert_dictation_text({ text }) {
      fake.pasted.push(text);
      return {
        pasteAttempted: true,
        pasteSent: true,
        message: "insertion_pasted",
      };
    },
    copy_text({ text }) {
      fake.copied.push(text);
    },

    get_personalization: () => structuredClone(fake.vocabulary),
    save_personalization({ data }) {
      fake.vocabulary = structuredClone(data);
      if (!data.screenWords) fake.screenWords = null;
      return structuredClone(data);
    },
    forget_learned({ heard, meant }) {
      const { corrections, terms } = fake.vocabulary;
      fake.vocabulary.corrections = corrections.filter(
        (fix) => fix.heard !== heard || fix.meant !== meant,
      );
      fake.vocabulary.terms = terms.filter(
        (term) => !term.learned || term.text !== meant,
      );
      return structuredClone(fake.vocabulary);
    },

    claim_overlay: () => ({ epoch: 1, revision: 0 }),
    update_overlay({ snapshot }) {
      fake.overlay = snapshot;
    },
    overlay_snapshot: () => ({ epoch: 0, revision: 0, ...hidden }),

    update_status: () => ({ state: "idle" }),
    check_for_updates: () => ({ state: "latest" }),
    "plugin:app|version": () => "0.3.0",

    "plugin:event|listen"({ event, handler }) {
      if (!listeners.has(event)) listeners.set(event, new Set());
      listeners.get(event).add(handler);
      return ++nextId;
    },
    "plugin:global-shortcut|register"({ shortcuts: names, handler }) {
      if (
        names.some((name) => fake.taken.includes(name) || shortcuts.has(name))
      )
        throw "shortcut_taken";
      for (const name of names) shortcuts.set(name, handler);
    },
    "plugin:global-shortcut|unregister"({ shortcuts: names }) {
      for (const name of names) shortcuts.delete(name);
    },
  };
  const hidden = {
    phase: "hidden",
    text: "",
    hint: "",
    keys: [],
    tone: "voice",
    learned: null,
  };

  const fake = {
    key: setup.key,
    system: {
      microphone: setup.microphone,
      typing: setup.typing,
      typingSetting: setup.setting,
      opensAtLogin: false,
    },
    names: ["Built-in microphone", "Desk microphone"],
    /** Shortcuts other apps have. */
    taken: [],
    /** What the live connection and the full recording are understood as. */
    said: "Let's meet at ten on Friday.",
    realtimeSaid: null,
    realtimeError: null,
    recorded: "Let's meet at ten on Friday.",
    tidied: null,
    vocabulary: {
      appContext: true,
      screenWords: true,
      learnCorrections: true,
      terms: [],
      corrections: [],
    },
    screenWords: null,

    /** Everything the page asked for, without the key. */
    calls: [],
    pasted: [],
    copied: [],
    /** The last thing the overlay was told to show. */
    overlay: hidden,

    /** Which shortcuts YapYap has right now. */
    get shortcuts() {
      return [...shortcuts.keys()];
    },
    count: (command) =>
      fake.calls.filter((call) => call.command === command).length,
    /** Makes a command answer something else: a value, or a function. */
    answer(command, answer) {
      answers[command] = typeof answer === "function" ? answer : () => answer;
    },
    /** Makes a command fail with a code. */
    refuse(command, code) {
      answers[command] = () => {
        throw code;
      };
    },
    /** Makes a command wait until `fake.go[command]()`. */
    hold(command) {
      const { promise, resolve } = Promise.withResolvers();
      held.set(command, promise);
      fake.go[command] = () => {
        held.delete(command);
        resolve();
      };
    },
    go: {},
    emit(event, payload) {
      for (const id of listeners.get(event) ?? [])
        callbacks.get(id)?.({ event, id, payload });
    },
    /** Presses a shortcut, by default the one for dictation. */
    press: (name) => turn("Pressed", name),
    release: (name) => turn("Released", name),
    /** Loudness from the microphone, one number for every 50 ms. */
    hear(...levels) {
      for (const rms of levels) {
        if (!capture) return;
        capture.levels += 1;
        capture.events.onmessage({ type: "level", rms });
      }
    },
    /** Live words, or anything else a connection can say. */
    words: (text) => send({ kind: "delta", itemId: "words", text }),
    live: (event, streamId) => send(event, streamId),
    microphoneEnds: (reason) =>
      capture?.events.onmessage({ type: "ended", reason }),
  };
  window.fake = fake;

  window.isTauri = true;
  window.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: "main" },
      currentWebview: { windowLabel: "main", label: "main" },
    },
    transformCallback(callback) {
      const id = ++nextId;
      callbacks.set(id, callback);
      return id;
    },
    unregisterCallback: (id) => callbacks.delete(id),
    async invoke(command, args = {}) {
      const { key, ...rest } = args instanceof Uint8Array ? {} : args;
      fake.calls.push({ command, args: rest });
      if (held.has(command)) await held.get(command);
      return answers[command]?.(args) ?? null;
    },
  };
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
})();
