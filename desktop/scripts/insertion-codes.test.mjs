import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { insertionCodes, insertionMessage, isInsertionCode } from "../src/insertion.ts";
import * as macos from "../src/platform/platform.macos.ts";
import * as windows from "../src/platform/platform.windows.ts";
import * as unsupported from "../src/platform/platform.unsupported.ts";
// The platform module this run resolves through the package "imports" condition.
import * as active from "#platform";

const rust = readFileSync(
  new URL("../src-tauri/src/platform/insertion_shared.rs", import.meta.url),
  "utf8",
);
const rustCodes = [...rust.matchAll(/"(insertion_[a-z0-9_]+)"/g)].map((match) => match[1]);

test("every Rust insertion code has one sentence and unknown codes stay hidden", () => {
  assert.deepEqual([...insertionCodes].sort(), [...new Set(rustCodes)].sort());
  const fallback = insertionMessage("private-marker");
  assert.equal(fallback.includes("private-marker"), false);
  for (const code of ["__proto__", "constructor", "insertion_target_unavailable", ""]) {
    assert.equal(isInsertionCode(code), false);
    assert.equal(insertionMessage(code), fallback);
    for (const platform of [macos, windows, unsupported])
      assert.equal(platform.insertionErrorMessage(code), undefined);
  }
  for (const code of insertionCodes) {
    const mac = macos.insertionErrorMessage(code);
    const win = windows.insertionErrorMessage(code);
    const shown = insertionMessage(code);
    assert.equal(unsupported.insertionErrorMessage(code), undefined);
    assert.equal(shown.includes(code), false);
    const own = active.insertionErrorMessage(code);
    if (own) assert.equal(shown, own);
    assert.ok(win || mac || shown !== fallback, code);
    assert.equal(isInsertionCode(code), true);
    assert.equal(isInsertionCode(`${code}+insertion_restore_pending`), true);
    assert.equal(isInsertionCode(`${code}+other`), false);
  }
  assert.equal(
    insertionMessage("insertion_caret_moved+insertion_restore_pending"),
    "Text cursor moved; text was kept for Copy. Clipboard restore is pending; use Restore previous clipboard.",
  );
  assert.equal(
    insertionMessage("insertion_clipboard_changed+insertion_replace_explicitly"),
    "Clipboard changed; newer contents were preserved. Use Copy without backup to replace it explicitly.",
  );
  assert.equal(
    macos.insertionErrorMessage("insertion_accessibility_denied"),
    "Allow YapYap in System Settings → Privacy & Security → Accessibility, then try again. No paste or clipboard change was made.",
  );
  assert.equal(
    windows.insertionErrorMessage("insertion_paste_rejected"),
    "Windows did not accept the paste keystrokes.",
  );
});
