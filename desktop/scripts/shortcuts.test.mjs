import assert from "node:assert/strict";
import test from "node:test";
import {
  acceptableShortcut,
  cancelShortcuts,
  heldModifiers,
  ScopedShortcut,
  ShortcutBinding,
  shortcutFromKey,
  usesFunctionKey,
} from "../src/shortcuts.ts";
import { settle } from "./fakes.mjs";

const key = (changes) => ({
  code: "KeyA",
  ctrlKey: true,
  altKey: false,
  shiftKey: false,
  metaKey: false,
  repeat: false,
  ...changes,
});

test("a shortcut is one key with a modifier, wherever the letter is printed", () => {
  assert.equal(shortcutFromKey(key({ code: "KeyZ", altKey: true, shiftKey: true })), "Ctrl+Alt+Shift+Z");
  assert.equal(shortcutFromKey(key({ code: "F8", ctrlKey: false, metaKey: true })), "Super+F8");
  assert.equal(shortcutFromKey(key({ code: "ArrowUp" })), "Ctrl+Up");
  for (const change of [
    { code: "Escape" },
    { code: "ControlLeft" },
    { repeat: true },
    { ctrlKey: false },
    { ctrlKey: false, shiftKey: true },
    { code: "Backquote" },
  ])
    assert.equal(shortcutFromKey(key(change)), null);
  assert.deepEqual(heldModifiers(key({ shiftKey: true })), ["Ctrl", "Shift"]);
});

test("stored shortcuts are checked before they are used", () => {
  for (const good of ["Ctrl+Alt+F8", "Super+Space", "Ctrl+Shift+1", "Alt+PageDown"])
    assert.equal(acceptableShortcut(good), true, good);
  for (const bad of ["", "F8", "Shift+A", "Ctrl+", "Ctrl+Escape", "Ctrl+Alt", "Ctrl+Alt+F25", "Hyper+A"])
    assert.equal(acceptableShortcut(bad), false, bad);
});

test("only F1 to F24 need a word about Fn", () => {
  for (const yes of ["Ctrl+Alt+F8", "Alt+F1", "Super+F12"])
    assert.equal(usesFunctionKey(yes), true, yes);
  for (const no of ["Alt+F", "Alt+D", "Ctrl+Alt+1", "Ctrl+Right"])
    assert.equal(usesFunctionKey(no), false, no);
});

test("Esc cancels on its own and while the shortcut's modifiers are still down", () => {
  assert.deepEqual(cancelShortcuts("Ctrl+Alt+F8"), ["Escape", "Ctrl+Alt+Escape"]);
  assert.deepEqual(cancelShortcuts(null), ["Escape"]);
});

function registry() {
  const taken = new Set();
  const refuse = new Set();
  const stuck = new Set();
  const binding = new ShortcutBinding(
    async (shortcut) => {
      if (refuse.has(shortcut)) throw "shortcut_taken";
      taken.add(shortcut);
    },
    async (shortcut) => {
      if (stuck.has(shortcut)) throw "shortcut_unavailable";
      taken.delete(shortcut);
    },
  );
  return { taken, refuse, stuck, binding };
}

test("a conflict, or an old shortcut that won't go away, leaves the working one in place", async () => {
  const { taken, refuse, stuck, binding } = registry();
  await binding.apply("Ctrl+A");
  refuse.add("Ctrl+Q");
  await assert.rejects(binding.apply("Ctrl+Q"));
  assert.equal(binding.active, "Ctrl+A");
  stuck.add("Ctrl+A");
  await assert.rejects(binding.apply("Ctrl+B"));
  assert.deepEqual([...taken], ["Ctrl+A"]);
  stuck.clear();
  assert.equal(await binding.apply("Ctrl+B"), true);
  assert.deepEqual([...taken], ["Ctrl+B"]);
});

test("a paused shortcut comes back after choosing nothing, itself or a taken one", async () => {
  const { taken, refuse, binding } = registry();
  await binding.apply("Ctrl+A");
  await binding.suspend();
  assert.equal(binding.available, false);
  assert.equal(taken.size, 0);
  await binding.resume();
  assert.equal(binding.available, true);
  refuse.add("Alt+B");
  await binding.suspend();
  await assert.rejects(binding.apply("Alt+B"));
  assert.deepEqual([...taken], ["Ctrl+A"]);
  await binding.suspend();
  await binding.apply("Ctrl+A");
  assert.equal(binding.available, true);
});

test("a key taken for a moment is given back, even when that moment ended early", async () => {
  const actions = [];
  let registered;
  const scope = new ScopedShortcut(
    () => {
      actions.push("register");
      return new Promise((resolve) => (registered = resolve));
    },
    async () => void actions.push("unregister"),
  );
  const done = scope.setActive(true);
  void scope.setActive(false);
  registered();
  await done;
  assert.deepEqual(actions, ["register", "unregister"]);
});

test("a key another app has is asked for once per dictation", async () => {
  let attempts = 0;
  const scope = new ScopedShortcut(
    async () => {
      attempts++;
      throw "shortcut_taken";
    },
    async () => assert.fail("nothing was registered"),
  );
  await scope.setActive(true);
  await scope.setActive(true);
  await settle();
  assert.equal(attempts, 1);
  await scope.setActive(false);
  await scope.setActive(true);
  assert.equal(attempts, 2);
});
