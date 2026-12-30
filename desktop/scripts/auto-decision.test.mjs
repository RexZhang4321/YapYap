import assert from "node:assert/strict";
import test from "node:test";
import { decideCleanup } from "../src/autoDecision.ts";

test("cleanup runs only when it can visibly help", () => {
  const cases = [
    ["Send the report to Jane by Friday.", false, "already_clean"],
    ["你好，今天下午三点开会。", false, "already_clean"],
    ["Yes", false, "too_short"],
    ["ok thanks", false, "too_short"],
    ["Um, send the report to Jane.", true, "fillers"],
    ["Send the report, uh, tomorrow.", true, "fillers"],
    ["send the report to jane by friday", true, "punctuation"],
    ["Send the report to Jane by Friday", true, "punctuation"],
    ["send the report to Jane by Friday.", true, "capitalization"],
    ["Send the report. then call Jane.", true, "capitalization"],
    ["Send the report , then call Jane.", true, "spacing"],
    [Array.from({ length: 30 }, () => "word").join(" ") + ".", true, "punctuation"],
    ["Send it to Jane on Tuesday, no wait, Wednesday.", true, "self_correction"],
    ["Set the timeout to 30, sorry, 60 seconds.", true, "self_correction"],
    ["It's fine, I mean, mostly fine.", true, "self_correction"],
    ["Scratch that, ship it next week.", true, "self_correction"],
    ["It ships Friday. Actually, make that Monday morning.", true, "self_correction"],
    ["It ships Friday. Actually make that Monday morning.", true, "self_correction"],
    ["Send it at two, actually make it three.", true, "self_correction"],
    ["Send it at two actually, make it three.", true, "self_correction"],
    ["Actually, make it four copies.", true, "self_correction"],
    ["Actually make that 5 PM.", true, "self_correction"],
    ["Ship Friday — actually, MAKE THAT Monday.", true, "self_correction"],
    ["I I think we should ship it.", true, "stutter"],
    ["We should we should ship it.", true, "stutter"],
    ["You know, the build is, like, broken.", true, "fillers"],
    ["Can you make that button blue?", false, "already_clean"],
    ["We actually make it in Berlin.", false, "already_clean"],
    ["They actually make that part in Japan.", false, "already_clean"],
    ["Did you actually make that yourself?", false, "already_clean"],
    ["Actually, we make it in Berlin.", false, "already_clean"],
    ["I'm sorry for the delay.", false, "already_clean"],
    ["There is no milk left.", false, "already_clean"],
    ["I like this plan.", false, "already_clean"],
    ["That was very very good.", false, "already_clean"],
  ];
  for (const [text, run, reason] of cases) {
    assert.deepEqual(decideCleanup(text), { run, reason }, text);
  }
  // Quoted or embedded filler words are content, not hesitation.
  assert.equal(decideCleanup("Type the word `um` here.").reason, "already_clean");
  assert.equal(decideCleanup("The drum kit is loud.").reason, "already_clean");
  // Numbers and abbreviations are not sentence breaks.
  assert.equal(decideCleanup("Version 3.5 ships at 9 a.m. tomorrow.").run, false);
});
