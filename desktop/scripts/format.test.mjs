import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { ago, apartFrom, clock, seconds, waveform } from "../src/format.ts";
import { loudness } from "../src/voiceBars.ts";

test("times read the way people say them", () => {
  const minute = 60_000;
  const cases = [
    [0, "Just now"],
    [59_000, "Just now"],
    [2 * minute, "2 min ago"],
    [60 * minute, "1 hour ago"],
    [5 * 60 * minute, "5 hours ago"],
    [25 * 60 * minute, "Yesterday"],
    [72 * 60 * minute, "3 days ago"],
  ];
  for (const [age, text] of cases) assert.equal(ago(1e12 - age, 1e12), text);
  assert.equal(clock(0.2), "0:01");
  assert.equal(clock(83), "1:23");
  assert.equal(seconds(12), "0.1 seconds");
  assert.equal(seconds(1340), "1.3 seconds");
  assert.equal(seconds(12_400), "12 seconds");
});

test("a waveform keeps the loudest moments and fits any length", () => {
  assert.equal(waveform([], 5, loudness).length, 5);
  assert.deepEqual(waveform([0.2], 3, (rms) => rms), [0.2, 0.2, 0.2]);
  assert.deepEqual(waveform([0, 1, 0, 0, 0.5, 0], 3, (rms) => rms), [1, 0, 0.5]);
  assert.equal(loudness(0), 0);
  assert.equal(loudness(1), 1);
});

test("words get a space only where they would stick to others, as in native code", () => {
  const source = readFileSync(
    new URL("../src-tauri/src/platform/insertion_shared.rs", import.meta.url),
    "utf8",
  );
  // The cases of the native test: what is before the cursor, the words, and the result.
  const cases = [...source.matchAll(/\((None|Some\('(.+?)'\)), "(.*?)", "(.*?)"\),/g)];
  assert.ok(cases.length > 15);
  const text = (rust = "") => rust.replaceAll("\\n", "\n");
  for (const [, , before, words, expected] of cases)
    assert.equal(apartFrom(text(before), text(words)), text(expected), `after "${before}"`);
});
