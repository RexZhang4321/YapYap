import test from "node:test";
import assert from "node:assert/strict";
import { addTerms, learnedSummary, parseTerms, personalize } from "../src/personalization.ts";

test("vocabulary input splits on commas and lines and drops invalid terms", () => {
  assert.deepEqual(parseTerms("YapYap, Tauri\n  Jing   xuan ,,<bad>, " + "x".repeat(65)), [
    "YapYap",
    "Tauri",
    "Jing xuan",
  ]);
});

test("adding a term again updates its spelling instead of duplicating it", () => {
  const data = { appContext: true, terms: [{ text: "yapyap", learned: true, uses: 2 }], corrections: [] };
  const next = addTerms(data, "YapYap, Tauri");
  assert.deepEqual(next.terms.map((t) => [t.text, t.learned]), [["YapYap", false], ["Tauri", false]]);
  assert.equal(data.terms[0].text, "yapyap", "input data is not mutated");
});

test("personalization never fails or blanks a transcript", async () => {
  assert.equal(await personalize(async () => "Tauri app", "tari app"), "Tauri app");
  assert.equal(await personalize(async () => { throw "personalization_unavailable"; }, "tari app"), "tari app");
  assert.equal(await personalize(async () => "  ", "tari app"), "tari app");
  assert.equal(await personalize(async () => 42, "tari app"), "tari app");
});

test("learned summary names each fix or explains why nothing was learned", () => {
  assert.match(learnedSummary([]), /No word fixes found/);
  assert.equal(
    learnedSummary([{ heard: "tari", meant: "Tauri", rule: true }]),
    "Learned “tari” → “Tauri”.",
  );
});
