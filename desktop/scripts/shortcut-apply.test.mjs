import assert from "node:assert/strict";
import test from "node:test";
import { acceptableShortcut } from "../src/shortcutController.ts";

test("dictation shortcuts require a modifier and a single non-modifier key", () => {
  for (const shortcut of [
    "Ctrl+Alt+F8",
    "Alt+F9",
    "Super+Space",
    "Ctrl+Shift+A",
    "Alt+Delete",
    "Ctrl+F24",
    "Super+9",
  ]) {
    assert.equal(acceptableShortcut(shortcut), true, shortcut);
  }
  for (const shortcut of [
    "",
    "F8",
    "Shift+F8",
    "Ctrl+",
    "Ctrl+Alt",
    "ctrl+alt+f8",
    "Ctrl+Alt+F8+A",
    "Ctrl+Escape",
    "Ctrl+F25",
    "Alt+F0",
    "Ctrl+Hello",
    "Ctrl+Alt+F8 ",
  ]) {
    assert.equal(acceptableShortcut(shortcut), false, shortcut);
  }
});
