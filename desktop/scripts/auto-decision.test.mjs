import assert from "node:assert/strict";
import test from "node:test";
import { decideCleanup } from "../src/autoDecision.ts";
import { TranscriptionSession } from "../src/transcriptionSession.ts";
import { ProcessingTimings } from "../src/processingTimings.ts";
import { parseLedger, recordDictation, estimatedSavedMs, summarizeLedger } from "../src/latencyLedger.ts";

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
    ["I I think we should ship it.", true, "stutter"],
    ["We should we should ship it.", true, "stutter"],
    ["You know, the build is, like, broken.", true, "fillers"],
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

const insertingDestination = (inserted) => ({
  capture: async () => {}, discard: async () => {},
  insert: async (_id, text) => {
    inserted.push(text);
    return { pasteAttempted: true, pasteSent: true, clipboardRestored: true, message: "Inserted" };
  },
});

test("automatic mode skips cleanup for tidy text and records the decision", async () => {
  let cleans = 0;
  const inserted = [];
  const session = new TranscriptionSession(async () => "Already tidy words here.", () => {}, () => {},
    insertingDestination(inserted), { clean: async text => { cleans++; return text; } });
  session.begin(true, true, true, true);
  session.capture(new Blob([new Uint8Array(48)]));
  await session.transcribe();
  assert.equal(cleans, 0);
  assert.deepEqual(session.cleanupDecision, { run: false, reason: "already_clean" });
  assert.equal(session.metrics.display("cleanup"), "Skipped");
  assert.notEqual(session.metrics.display("decision"), "Skipped");
  assert.deepEqual(inserted, ["Already tidy words here."]);
});

test("automatic mode still cleans text with fillers", async () => {
  let cleans = 0;
  const session = new TranscriptionSession(async () => "um send it", () => {}, () => {},
    undefined, { clean: async () => { cleans++; return "Send it."; } });
  session.begin(false, true, true, true);
  session.capture(new Blob([new Uint8Array(48)]));
  await session.transcribe();
  assert.equal(cleans, 1);
  assert.equal(session.outputText, "Send it.");
  assert.equal(session.cleanupDecision.reason, "fillers");
});

test("manual mode keeps today's behavior: no decision stage", async () => {
  let cleans = 0;
  const session = new TranscriptionSession(async () => "Already tidy words here.", () => {}, () => {},
    undefined, { clean: async text => { cleans++; return text; } });
  session.begin(false, true, true, false);
  session.capture(new Blob([new Uint8Array(48)]));
  await session.transcribe();
  assert.equal(cleans, 1);
  assert.equal(session.cleanupDecision, null);
  assert.equal(session.metrics.display("decision"), "Skipped");
});

test("automatic mode uses completed live words without uploading", async () => {
  let uploads = 0;
  const session = new TranscriptionSession(async () => { uploads++; return "Full words."; }, () => {}, () => {});
  session.begin(false, false, true, true);
  session.capture(new Blob([new Uint8Array(48)]));
  await session.transcribe(async () => "Live words.", true);
  assert.equal(uploads, 0);
  assert.equal(session.transcript, "Live words.");
  assert.equal(session.transcriptSource, "live");
  assert.equal(session.metrics.display("transcription"), "Skipped");
});

test("automatic mode falls back to full audio when live words are incomplete", async () => {
  let uploads = 0, releases = 0;
  const session = new TranscriptionSession(async () => { uploads++; return "Full words."; }, () => {},
    () => { releases++; });
  session.begin(false, false, true, true);
  session.capture(new Blob([new Uint8Array(48)]));
  await session.transcribe(async () => { throw "transcription_live_unavailable"; }, true);
  assert.equal(uploads, 1);
  assert.equal(session.transcript, "Full words.");
  assert.equal(session.transcriptSource, "full_audio_fallback");
  assert.equal(session.state, "ready");
  assert.equal(releases, 1);
  assert.notEqual(session.metrics.display("transcription"), "Skipped");
});

test("latency ledger keeps only counts and durations and estimates time saved", () => {
  let clock = 0;
  const run = (cleanupMs, skipped) => {
    const metrics = new ProcessingTimings("t", () => clock);
    metrics.start("decision"); clock += 1; metrics.end("decision");
    if (skipped) metrics.skip("cleanup");
    else { metrics.start("cleanup"); clock += cleanupMs; metrics.end("cleanup"); }
    metrics.finish("completed");
    return { metrics, autoDecide: true, transcriptSource: "full_audio",
      cleanupDecision: { run: !skipped, reason: skipped ? "already_clean" : "fillers" } };
  };
  let ledger = parseLedger(null);
  ledger = recordDictation(ledger, run(800, false));
  ledger = recordDictation(ledger, run(0, true));
  ledger = recordDictation(ledger, run(0, true));
  assert.equal(ledger.cleanupRuns, 1);
  assert.equal(ledger.cleanupSkipped, 2);
  assert.equal(estimatedSavedMs(ledger), 1600 - 3);
  const restored = parseLedger(JSON.stringify({ ...ledger, transcript: "private", cleanupMs: -5 }));
  assert.equal("transcript" in restored, false);
  assert.equal(restored.cleanupMs, 0);
  assert.match(summarizeLedger(ledger), /skipped 2/);
  assert.equal(recordDictation(ledger, { ...run(5, false), autoDecide: false }), ledger);
});
