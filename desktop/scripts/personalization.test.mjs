import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { addTerms, MAX_TERM_CHARS, parseTerms, RULE_MIN_COUNT, termProblem } from "../src/personalization.ts";

test("several names can be added at once, one per comma or line", () => {
  assert.deepEqual(parseTerms("YapYap, Tauri\n  Jing   xuan ,, "), ["YapYap", "Tauri", "Jing xuan"]);
});

test("a name that can't be used is explained instead of dropped", () => {
  assert.equal(termProblem("Zhāng Wěi"), null);
  assert.equal(termProblem("😀".repeat(MAX_TERM_CHARS)), null);
  assert.match(termProblem("x".repeat(MAX_TERM_CHARS + 1)), /64 characters/);
  assert.match(termProblem("<b>"), /Leave out/);
});

test("adding a name again changes how it's written, not how often it was used", () => {
  const data = {
    appContext: true,
    screenWords: true,
    learnCorrections: true,
    terms: [{ text: "yapyap", learned: true, uses: 2 }, { text: "Rust", learned: false, uses: 1 }],
    corrections: [],
  };
  assert.deepEqual(addTerms(data, ["YapYap", "Tauri"]).terms, [
    { text: "YapYap", learned: false, uses: 2 },
    { text: "Tauri", learned: false, uses: 0 },
    { text: "Rust", learned: false, uses: 1 },
  ]);
  assert.equal(data.terms[0].text, "yapyap");
});

test("the limits are the ones native code has", () => {
  const rust = readFileSync(new URL("../src-tauri/src/personalization.rs", import.meta.url), "utf8");
  assert.match(rust, new RegExp(`MAX_TERM_CHARS: usize = ${MAX_TERM_CHARS};`));
  assert.match(rust, new RegExp(`RULE_MIN_COUNT: u32 = ${RULE_MIN_COUNT};`));
});
