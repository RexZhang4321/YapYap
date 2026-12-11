import assert from "node:assert/strict";
import test from "node:test";
import { ApplicationModel } from "../src/applicationModel.ts";
import { preferencesSaveFailed } from "#platform";
import { bindPreferences } from "../src/preferenceBinding.ts";
import { createUiStore } from "../src/ui/store.ts";

function storage(initial = null) {
  const values = new Map();
  if (initial !== null) values.set("com.jingxuan-zhang.yapyap/preferences", initial);
  return {
    getItem: (key) => values.get(key) ?? null,
    setItem: (key, value) => values.set(key, value),
    values,
  };
}

test("a failed preference write reports the platform sentence and does not throw", () => {
  const previous = globalThis.localStorage;
  const model = new ApplicationModel();
  const ui = createUiStore(model);
  globalThis.localStorage = {
    getItem: () => null,
    setItem: () => {
      throw new Error("quota");
    },
  };
  try {
    const preferences = bindPreferences(ui, model, () => undefined);
    model.setPreferences({ shortcut: "Alt+F9" });
    assert.doesNotThrow(() => preferences.save());
    assert.equal(ui.control("status").text, preferencesSaveFailed);
    assert.equal(model.preferences.shortcut, "Alt+F9");
  } finally {
    if (previous === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = previous;
  }
});

test("saved preferences load back and a microphone change does not refresh the session", () => {
  const previous = globalThis.localStorage;
  const disk = storage(JSON.stringify({ shortcut: "Alt+F9", microphone: "desk", cleanup: false }));
  globalThis.localStorage = disk;
  const model = new ApplicationModel();
  const ui = createUiStore(model);
  let refreshes = 0;
  try {
    const preferences = bindPreferences(ui, model, () => refreshes++);
    assert.equal(model.preferences.shortcut, "Alt+F9");
    assert.equal(model.preferences.cleanup, false);
    assert.equal(model.readiness.selectedMicrophone, "desk");
    ui.control("microphone").value = "headset";
    ui.dispatch("microphone", "change", new Event("change"));
    assert.equal(model.preferences.microphone, "headset");
    assert.equal(refreshes, 0);
    assert.equal(JSON.parse(disk.values.get("com.jingxuan-zhang.yapyap/preferences")).microphone, "headset");
    ui.control("cleanup-enabled").checked = true;
    ui.dispatch("cleanup-enabled", "change", new Event("change"));
    assert.equal(model.preferences.cleanup, true);
    assert.equal(refreshes, 1);
    const status = ui.control("status").text;
    preferences.save();
    assert.equal(ui.control("status").text, status);
  } finally {
    if (previous === undefined) delete globalThis.localStorage;
    else globalThis.localStorage = previous;
  }
});
