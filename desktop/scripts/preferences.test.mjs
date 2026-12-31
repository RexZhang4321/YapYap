import assert from "node:assert/strict";
import test from "node:test";
import { defaultPreferences, readPreferences, writePreferences } from "../src/preferences.ts";

const read = (saved) => readPreferences(JSON.stringify(saved)).preferences;

test("a new user gets the defaults, and unreadable settings don't break anything", () => {
  for (const raw of [null, "", "{", "[]", "null", "42", '"text"'])
    assert.deepEqual(readPreferences(raw), {
      preferences: { ...defaultPreferences },
      returning: false,
      browserMicrophone: "",
    });
});

test("settings are the same after storing and reading them", () => {
  const preferences = {
    shortcut: "Super+Shift+D",
    talk: "tap",
    showWords: false,
    tidy: false,
    check: "never",
    engine: "realtime-mini",
    microphone: "Desk microphone",
    welcomed: true,
  };
  const stored = readPreferences(writePreferences(preferences));
  assert.deepEqual(stored.preferences, preferences);
  assert.equal(stored.returning, true);
  assert.equal(stored.browserMicrophone, "");
});

test("speech model engine defaults to realtime-mini, migrates today, and is forced outside dev builds", () => {
  assert.equal(defaultPreferences.engine, "realtime-mini");
  for (const engine of ["live", "realtime-mini", "realtime"]) {
    const raw = writePreferences({ ...defaultPreferences, engine });
    assert.equal(readPreferences(raw, false, true).preferences.engine, engine);
    assert.equal(
      readPreferences(raw, false, false).preferences.engine,
      "realtime-mini",
    );
    assert.equal(readPreferences(raw).preferences.engine, "realtime-mini");
  }
  // Earlier stored "today" and any unknown value map to the new default in both build kinds.
  for (const stored of ["today", "gpt-live-1.2", "", 42, null]) {
    const raw = JSON.stringify({ engine: stored });
    assert.equal(
      readPreferences(raw, false, true).preferences.engine,
      "realtime-mini",
    );
    assert.equal(
      readPreferences(raw, false, false).preferences.engine,
      "realtime-mini",
    );
  }
});

test("settings from version 0.2 keep their meaning", () => {
  const earlier = {
    live: true,
    cleanup: true,
    fullAudio: true,
    autoDecide: true,
    microphone: "browser-id",
    shortcut: "Ctrl+Alt+D",
    action: "transcribe",
  };
  assert.deepEqual(readPreferences(JSON.stringify(earlier)), {
    preferences: { ...defaultPreferences, shortcut: "Ctrl+Alt+D" },
    returning: true,
    browserMicrophone: "browser-id",
  });
  assert.equal(read({ ...earlier, fullAudio: false }).check, "never");
  assert.equal(read({ ...earlier, autoDecide: false }).check, "always");
  assert.equal(read({ ...earlier, live: false }).check, "always");
  assert.equal(read({ ...earlier, live: false }).showWords, false);
  assert.equal(read({ ...earlier, cleanup: false }).tidy, false);
});

test("only new users get the new shortcut", () => {
  const shortcut = (raw, usedEarlier) =>
    readPreferences(raw, usedEarlier).preferences.shortcut;
  assert.equal(shortcut(null, false), defaultPreferences.shortcut);
  // Version 0.2 stored nothing until a setting was changed.
  assert.equal(shortcut(null, true), "Ctrl+Alt+F8");
  assert.equal(readPreferences(null, true).returning, true);
  assert.equal(shortcut('{"shortcut":"Ctrl+Alt+K"}', true), "Ctrl+Alt+K");
});

test("values that make no sense are replaced one by one", () => {
  const strange = read({
    shortcut: "Shift+A",
    talk: "shout",
    showWords: "yes",
    tidy: false,
    check: "sometimes",
    microphoneName: 7,
    welcomed: 1,
  });
  assert.deepEqual(strange, { ...defaultPreferences, tidy: false });
});

test("nothing but settings is ever stored", () => {
  const stored = JSON.parse(writePreferences({ ...defaultPreferences }));
  assert.deepEqual(Object.keys(stored).sort(), [
    "check", "engine", "microphoneName", "shortcut", "showWords", "talk", "tidy", "welcomed",
  ]);
});
