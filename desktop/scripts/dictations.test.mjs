import assert from "node:assert/strict";
import test from "node:test";
import { PROFILE_PATIENCE } from "../src/dictation.ts";
import { DONE_MS, ESCAPE_MS, STALLED_MS, STILL_WORKING_MS } from "../src/dictations.ts";
import { homeView } from "../src/homeView.ts";
import { defaultPreferences } from "../src/preferences.ts";
import { open, room, settle, wav } from "./fakes.mjs";

const refused = (message) => ({
  pasteAttempted: false,
  pasteSent: false,
  message,
});
/** Pasting works (again). */
const pastes = (w) => (_id, text) => {
  w.native.pasted.push(text);
  return { pasteAttempted: true, pasteSent: true, message: "insertion_pasted" };
};
const main = defaultPreferences.shortcut;
/** Esc, with the shortcut's other keys still held. */
const heldEsc = main.replace(/[^+]+$/, "Escape");

test("holding the shortcut, talking and letting go pastes the words once", async () => {
  const w = await open();
  await w.press();
  assert.equal(w.overlay.phase, "listening");
  assert.equal(w.native.count("rememberPlace"), 1, "the place is remembered at the start");
  await w.speak();
  await w.hears("Let's meet");
  assert.equal(w.overlay.text, "Let's meet");
  assert.deepEqual(w.native.pasted, [], "words that can still change are never pasted");
  await w.release();
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.equal(w.overlay.phase, "done");
  assert.equal(w.native.microphone, null, "the microphone is off");
  assert.equal(w.native.count("transcribe"), 0);
  assert.equal(w.native.count("watchCorrections"), 1);
  await w.clock.advance(DONE_MS + 5);
  assert.equal(w.overlay.phase, "hidden");
  assert.equal(w.app.dictations.entries[0].text, "Let's meet at ten.");
  assert.equal(w.app.dictations.entries[0].placed, true);
});

test("each choice in Settings makes only the requests it needs", async () => {
  const untidy = "um let's meet at ten";
  for (const [preferences, engines, uploads, tidies] of [
    [{ check: "needed", showWords: true, tidy: true }, ["live", "realtime-mini"], 0, 0],
    [{ check: "needed", showWords: true, tidy: false }, ["live"], 0, 0],
    [{ check: "needed", showWords: false, tidy: true }, ["realtime-mini"], 0, 0],
    [{ check: "needed", showWords: false, tidy: false }, ["live"], 0, 0],
    [{ check: "never", showWords: false, tidy: true }, ["realtime-mini"], 0, 0],
    [{ check: "never", showWords: false, tidy: false }, ["live"], 0, 0],
    [{ check: "always", showWords: true, tidy: true }, ["live"], 1, 1],
    [{ check: "always", showWords: true, tidy: false }, ["live"], 1, 0],
    [{ check: "always", showWords: false, tidy: true }, [], 1, 1],
    [{ check: "always", showWords: false, tidy: false }, [], 1, 0],
  ]) {
    const w = await open({ preferences: { welcomed: true, ...preferences } });
    w.native.recorded = untidy;
    w.native.reply("tidy", "Let's meet at ten.");
    await w.press();
    await w.speak();
    await w.hears("um let's");
    const name = JSON.stringify(preferences);
    assert.equal(w.overlay.text, preferences.showWords ? "um let's" : "", name);
    w.native.said = untidy;
    await w.release();
    const started = w.native.calls
      .filter((c) => c.name === "live.start")
      .map((c) => c.args[3])
      .sort();
    assert.deepEqual(started, engines, name);
    assert.equal(w.native.count("transcribe"), uploads, name);
    assert.equal(w.native.count("tidy"), tidies, name);
    assert.deepEqual(w.native.pasted, [tidies ? "Let's meet at ten." : untidy], name);
  }
});

test("a change in Settings doesn't affect the dictation that is running", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always", tidy: false } });
  await w.press();
  await w.speak();
  w.app.setPreferences({ check: "never", tidy: true });
  await w.release();
  assert.equal(w.native.count("transcribe"), 1);
  assert.equal(w.native.count("tidy"), 0);
});

test("when the live words fail, the whole recording is used instead", async () => {
  const w = await open();
  w.native.recorded = "The whole recording.";
  await w.press();
  await w.speak();
  await w.hears("The who");
  for (const [id, receive] of w.native.streams)
    receive({ streamId: id, kind: "error", code: "live_disconnected" });
  await w.release();
  assert.deepEqual(w.native.pasted, ["The whole recording."]);
});

test("the overlay keeps the words it had when the keys were let go", async () => {
  const w = await open();
  w.native.reply("live.finish", () => {});
  await w.press();
  await w.speak();
  await w.hears("Let's meet");
  await w.release();
  assert.deepEqual([w.overlay.phase, w.overlay.text], ["working", "Let's meet"]);
  await w.hears("Let's meet at ten.");
  assert.equal(w.overlay.text, "Let's meet");
});

test("a connection that goes quiet is given up after a moment", async () => {
  const w = await open();
  w.native.reply("live.finish", () => {});
  await w.talk();
  assert.equal(w.overlay.phase, "working");
  await w.clock.advance(1100);
  assert.equal(w.overlay.text, "Still working…");
  await w.clock.advance(1300);
  assert.equal(w.native.count("transcribe"), 0);
  await w.clock.advance(200);
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
});

test("'Never' keeps a recording rather than sending it unasked", async () => {
  const w = await open({ preferences: { welcomed: true, check: "never" } });
  w.native.fail("live.finish", "live_disconnected");
  await w.talk();
  assert.equal(w.native.count("transcribe"), 0);
  assert.equal(w.app.dictations.kept.length, 1);
  assert.equal(w.overlay.text, "YapYap can't reach OpenAI.");
  await w.app.dictations.retry();
  assert.equal(w.native.count("transcribe"), 1);
  assert.equal(w.app.dictations.kept.length, 0);

  // Sound that wasn't understood isn't sent either.
  const unclear = await open({ preferences: { welcomed: true, check: "never" } });
  await unclear.talk("");
  assert.equal(unclear.native.count("transcribe"), 0);
  assert.equal(unclear.overlay.text, "Didn't catch that. Try again.");
});

test("a kept recording is finished later, and the shortcut pastes its words", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  assert.deepEqual(w.app.dictations.kept.map((kept) => kept.code), ["transcription_network_failed"]);
  assert.deepEqual(w.native.pasted, []);
  assert.equal(w.native.unfinished.at(-1), true, "quitting now would lose it");

  w.native.reply("transcribe", "Better late than never.");
  await w.app.dictations.retry();
  await settle();
  assert.equal(w.app.dictations.kept.length, 0);
  assert.equal(w.overlay.text, "Your words are ready.");
  assert.deepEqual(w.native.pasted, [], "they wait for a place");
  await w.tap();
  assert.deepEqual(w.native.pasted, ["Better late than never."]);
  assert.equal(w.overlay.phase, "done");
  assert.equal(w.native.unfinished.at(-1), false);
});

test("a failure leaves the shortcut working and Esc to other apps", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_timeout");
  await w.talk();
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
  w.native.reply("transcribe", "Next one.");
  await w.talk();
  assert.deepEqual(w.native.pasted, ["Next one."]);
  assert.equal(w.app.dictations.kept.length, 1, "the first recording is still there");
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("a message about an earlier failure is gone once words have landed, or while trying again", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "validation_network_failed");
  await w.talk();
  assert.equal(w.overlay.text, "YapYap can't reach OpenAI.");
  await w.clock.advance(500);
  w.native.reply("transcribe", "Let's meet at ten.");
  await w.talk();
  assert.equal(w.overlay.phase, "done");
  await w.clock.advance(DONE_MS + 5);
  assert.equal(w.overlay.phase, "hidden");
  assert.equal(w.app.dictations.kept.length, 1, "the window still offers to finish it");

  w.native.fail("transcribe", "validation_network_failed");
  await w.talk();
  w.native.reply("transcribe", () => {});
  void w.app.dictations.retry();
  await settle();
  assert.equal(w.overlay.phase, "hidden");
});

test("Esc stops a recording and forgets it", async () => {
  const w = await open();
  await w.press();
  assert.deepEqual([...w.native.shortcuts.keys()], [main, "Escape", heldEsc]);
  await w.speak();
  await w.press(heldEsc);
  await w.release();
  assert.equal(w.overlay.phase, "hidden");
  assert.equal(w.native.microphone, null);
  assert.deepEqual(w.native.pasted, []);
  assert.deepEqual(w.app.dictations.entries, []);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.native.count("transcribe"), 0);
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
  assert.equal(w.native.unfinished.at(-1), false);
});

test("Esc still works for a moment while the words are on their way", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  const slow = w.native.hold("transcribe");
  await w.talk();
  assert.ok(w.native.shortcuts.has("Escape"));
  await w.press("Escape");
  slow.answer("Too late.");
  await settle();
  assert.deepEqual(w.native.pasted, []);
  assert.deepEqual(w.app.dictations.entries, []);

  const slower = w.native.hold("transcribe");
  await w.talk();
  await w.clock.advance(ESCAPE_MS + 5);
  assert.ok(!w.native.shortcuts.has("Escape"), "it belongs to other apps again");
  slower.answer("In time.");
  await settle();
  assert.deepEqual(w.native.pasted, ["In time."]);
});

test("when another app has Esc, holding the shortcut's keys with it still cancels", async () => {
  const w = await open();
  w.native.shortcuts.set("Escape", () => {});
  await w.press();
  assert.ok(w.native.shortcuts.has(heldEsc));
  await w.press(heldEsc);
  assert.equal(w.app.dictations.recording, null);
  assert.deepEqual([...w.native.shortcuts.keys()], [main, "Escape"]);
});

test("the next dictation can start while the last one is finishing, and words keep their order", async () => {
  const w = await open();
  const waiting = [];
  w.native.reply("live.finish", (id) => {
    if (w.native.streamEngines.get(id) === "live") w.native.finishWords(id, "heard");
    else waiting.push(id);
  });
  await w.talk();
  await w.talk();
  assert.equal(w.app.dictations.active.length, 2);
  w.native.finishWords(waiting[1], "Second.");
  await settle();
  assert.deepEqual(w.native.pasted, []);
  w.native.finishWords(waiting[0], "First.");
  await settle();
  assert.deepEqual(w.native.pasted, ["First.", "Second."]);
  assert.deepEqual(w.app.dictations.entries.map((entry) => entry.text).sort(), ["First.", "Second."]);
});

test("words wait while the keys are held for the next dictation", async () => {
  const w = await open();
  const waiting = [];
  w.native.reply("live.finish", (id) => {
    if (w.native.streamEngines.get(id) === "live") w.native.finishWords(id, "heard");
    else waiting.push(id);
  });
  await w.talk();
  await w.press();
  w.native.finishWords(waiting[0], "First.");
  await settle();
  await w.speak(10);
  await w.clock.advance(100);
  assert.equal(w.native.count("paste"), 0, "the keys would get mixed up with the paste's");
  await w.release();
  await w.clock.advance(20);
  assert.deepEqual(w.native.pasted, ["First."]);
  assert.ok(w.app.dictations.last.total < 1000, "nobody waited for it");
  w.native.finishWords(waiting[1], "Second.");
  await settle();
  assert.deepEqual(w.native.pasted, ["First.", "Second."]);
});

test("a question about words that came up during the next dictation is still asked", async () => {
  const w = await open();
  const waiting = [];
  w.native.reply("live.finish", (id) => {
    if (w.native.streamEngines.get(id) === "live") w.native.finishWords(id, "heard");
    else waiting.push(id);
  });
  await w.talk();
  await w.press();
  w.native.finishWords(waiting[0], "First.");
  await w.speak();
  w.native.reply("paste", refused("insertion_focus_changed"));
  await w.release();
  await w.clock.advance(20);
  w.native.reply("paste", pastes(w));
  w.native.finishWords(waiting[1], "Second.");
  await settle();
  assert.deepEqual(w.native.pasted, ["Second."]);
  assert.equal(w.overlay.text, "You clicked somewhere else.");
  await w.tap();
  assert.deepEqual(w.native.pasted, ["Second.", "First."]);
});

test("words don't wait forever for earlier ones", async () => {
  const w = await open({ preferences: { welcomed: true, check: "never" } });
  const waiting = [];
  let liveCalls = 0;
  w.native.reply("live.finish", (id) => {
    if (w.native.streamEngines.get(id) === "live") {
      if (++liveCalls === 2) w.native.finishWords(id, "heard");
    } else waiting.push(id);
  });
  await w.talk();
  await w.talk();
  w.native.finishWords(waiting[1], "Second.");
  await w.clock.advance(4100);
  assert.deepEqual(w.native.pasted, ["Second."]);
});

test("pressing again when letting go was missed starts a new dictation", async () => {
  const w = await open();
  await w.press();
  await w.speak();
  await w.press();
  await w.speak();
  await w.release();
  await w.clock.advance(20);
  assert.equal(w.native.pasted.length, 2);
  assert.equal(w.app.dictations.active.length, 0);
});

test("a short tap explains how it works and records nothing", async () => {
  const w = await open();
  await w.tap();
  assert.equal(w.overlay.text, "Keep holding while you talk.");
  assert.equal(w.native.microphone, null);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.native.count("transcribe"), 0);
});

test("in Tap mode one press starts and the next one stops", async () => {
  const w = await open({ preferences: { welcomed: true, talk: "tap" } });
  await w.press();
  await w.release();
  await w.speak(2);
  assert.equal(w.overlay.phase, "listening");
  await w.press();
  await w.release();
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.equal(w.app.dictations.active.length, 0);
});

test("in Tap mode, pressing to stop just after it stopped by itself doesn't start again", async () => {
  const w = await open({ preferences: { welcomed: true, talk: "tap" } });
  await w.press();
  await w.speak();
  w.native.microphone.receive({ type: "ended" });
  await settle();
  await w.press();
  assert.equal(w.app.dictations.recording, null);
  await w.clock.advance(1600);
  await w.press();
  assert.notEqual(w.app.dictations.recording, null);
});

test("switching between Hold and Tap finishes what is being recorded", async () => {
  const w = await open();
  await w.press();
  await w.speak();
  w.app.setPreferences({ talk: "tap" });
  await settle();
  assert.equal(w.app.dictations.recording, null);
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
});

test("silence sends nothing more and says so briefly", async () => {
  const w = await open();
  await w.talk("", { level: room });
  assert.equal(w.overlay.text, "Didn't catch that. Try again.");
  assert.equal(w.native.count("transcribe"), 0);
  assert.deepEqual(w.app.dictations.kept, []);
  await w.clock.advance(1600);
  assert.equal(w.overlay.phase, "hidden");

  await w.talk("", { level: 0 });
  assert.equal(w.overlay.text, "Your microphone is silent.");
});

test("sound without words gets a second look, and longer recordings are kept", async () => {
  const w = await open();
  w.native.recorded = "";
  await w.talk("");
  assert.equal(w.native.count("transcribe"), 1);
  assert.deepEqual(w.app.dictations.kept, []);
  await w.talk("", { seconds: 6 });
  assert.deepEqual(w.app.dictations.kept.map((kept) => kept.code), ["transcription_empty"]);
});

test("with nowhere to paste, the words wait and the shortcut pastes them", async () => {
  const w = await open();
  w.native.reply("paste", refused("insertion_nowhere_to_paste"));
  await w.talk();
  const [entry] = w.app.dictations.entries;
  assert.equal(entry.placed, false);
  assert.equal(w.overlay.text, "Nowhere to paste that.");
  assert.equal(w.overlay.hint, "Click a text box, then press");
  assert.equal(w.overlay.keys.length, main.split("+").length);
  assert.equal(w.native.unfinished.at(-1), true);

  w.native.reply("paste", pastes(w));
  await w.press();
  assert.equal(w.overlay.text, "Nowhere to paste that.", "it stays while a tap may still become talking");
  await w.clock.advance(100);
  await w.release();
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  const places = w.native.calls.filter((call) => call.name === "rememberPlace");
  assert.deepEqual(places.at(-1).args, [entry.id, true], "the user insists on this place");
  assert.equal(entry.placed, true);
  assert.equal(w.overlay.phase, "done");
});

test("holding the shortcut instead starts a new dictation and leaves the old words in the list", async () => {
  const w = await open();
  w.native.reply("paste", refused("insertion_nowhere_to_paste"));
  await w.talk("Older words.");
  await w.press();
  await w.speak();
  assert.equal(w.overlay.phase, "listening");
  await w.release();
  assert.deepEqual(w.app.dictations.entries.map((entry) => entry.placed), [false, false]);
});

test("keys held a little long, without talking, still paste the waiting words", async () => {
  const w = await open();
  w.native.reply("paste", refused("insertion_nowhere_to_paste"));
  await w.talk("Waiting words.");
  w.native.reply("paste", pastes(w));
  await w.talk("", { level: room });
  assert.deepEqual(w.native.pasted, ["Waiting words."]);
});

test("copying words that weren't pasted settles them", async () => {
  const w = await open();
  w.native.reply("paste", refused("insertion_caret_moved"));
  await w.talk();
  const [entry] = w.app.dictations.entries;
  assert.equal(await w.app.copy(entry.text, entry), true);
  assert.deepEqual(w.native.copied, ["Let's meet at ten."]);
  assert.equal(entry.copied, true);
  assert.equal(w.native.unfinished.at(-1), false);
});

test("a text box clicked while talking is as good as one from the start", async () => {
  const w = await open();
  let looks = 0;
  w.native.reply("rememberPlace", () => {
    if (++looks === 1) throw "insertion_nowhere_to_paste";
  });
  await w.talk();
  assert.equal(looks, 2);
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
});

test("in YapYap's own window the words are typed at the cursor", async () => {
  const w = await open();
  w.native.fail("rememberPlace", "insertion_self_focused");
  w.browser.front = w.browser.box = true;
  await w.talk();
  assert.deepEqual(w.browser.typed, ["Let's meet at ten."]);
  assert.deepEqual(w.native.pasted, []);
  assert.equal(w.overlay.phase, "done");
  assert.equal(w.app.dictations.entries[0].placed, true);
});

test("a paste nobody can be sure of is not repeated by itself", async () => {
  const w = await open();
  w.native.hold("paste");
  await w.talk();
  await w.clock.advance(15_100);
  assert.equal(w.overlay.text, "YapYap can't tell if that pasted.");
  assert.equal(w.native.count("paste"), 1);
  await w.clock.advance(30_000);
  assert.equal(w.native.count("paste"), 1);
});

test("a clipboard that couldn't be put back is mentioned, but the words are in place", async () => {
  const w = await open();
  w.native.reply("paste", { pasteAttempted: true, pasteSent: true, message: "insertion_pasted_clipboard_lost" });
  await w.talk();
  assert.equal(w.overlay.text, "Pasted.");
  assert.equal(w.app.dictations.entries[0].placed, true);
});

test("Esc while the words are being placed leaves them in the list", async () => {
  const w = await open();
  const waiting = [];
  w.native.reply("live.finish", (id) => {
    if (w.native.streamEngines.get(id) === "live") w.native.finishWords(id, "heard");
    else waiting.push(id);
  });
  await w.talk();
  await w.talk();
  w.native.finishWords(waiting[1], "Second.");
  await settle();
  await w.press("Escape");
  w.native.finishWords(waiting[0], "First.");
  await settle();
  await w.clock.advance(4100);
  assert.deepEqual(w.native.pasted, ["First."]);
  assert.deepEqual(
    w.app.dictations.entries.map(({ text, placed }) => [text, placed]).sort(),
    [["First.", true], ["Second.", false]],
  );
});

test("a microphone that disconnects still gets its words pasted", async () => {
  const w = await open();
  await w.press();
  await w.speak();
  w.native.microphone.receive({ type: "ended" });
  await settle();
  await w.release();
  await w.clock.advance(30);
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.equal(w.overlay.text, "Your microphone disconnected.");
  assert.equal(w.app.dictations.active.length, 0);
});

test("while the keys are held it says the microphone disconnected, and the words wait", async () => {
  const w = await open();
  await w.press();
  await w.speak();
  w.native.microphone.receive({ type: "ended" });
  await settle();
  assert.deepEqual(
    [w.overlay.phase, w.overlay.text, w.overlay.hint],
    ["notice", "Your microphone disconnected.", "Let go to paste what YapYap heard."],
  );
  await w.clock.advance(6000);
  assert.equal(w.overlay.text, "Your microphone disconnected.", "for as long as they are held");
  assert.deepEqual(w.native.pasted, []);
  // After letting go it stays, instead of flashing "Still working…".
  await w.release();
  const until = ["notice", "That's what YapYap heard until then."];
  assert.deepEqual([w.overlay.phase, w.overlay.hint], until);
  await w.clock.advance(30);
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.deepEqual([w.overlay.phase, w.overlay.hint], until);

  // Words that aren't back yet when the keys go up. Nobody waited until then.
  const slow = await open();
  slow.native.reply("live.finish", () => {});
  await slow.press();
  await slow.speak();
  slow.native.microphone.receive({ type: "ended" });
  await slow.clock.advance(STILL_WORKING_MS + 200);
  await slow.release();
  assert.deepEqual([slow.overlay.phase, slow.overlay.hint], until);
  await slow.clock.advance(STILL_WORKING_MS + 1);
  assert.deepEqual([slow.overlay.phase, slow.overlay.text], ["working", "Still working…"]);

  // With Tap, there is nothing to let go of.
  const tapped = await open({ preferences: { welcomed: true, talk: "tap" } });
  tapped.native.reply("live.finish", () => {});
  await tapped.press();
  await tapped.release();
  await tapped.speak();
  tapped.native.microphone.receive({ type: "ended" });
  await settle();
  assert.deepEqual([tapped.overlay.phase, tapped.overlay.hint], until);

  // Esc takes the message away together with the recording.
  const cancelled = await open();
  await cancelled.press();
  await cancelled.speak();
  cancelled.native.microphone.receive({ type: "ended" });
  await settle();
  await cancelled.press("Escape");
  assert.equal(cancelled.overlay.phase, "hidden");
  assert.deepEqual(cancelled.native.pasted, []);
});

test("a microphone that disconnects before anything was heard says that, not 'try again'", async () => {
  const w = await open();
  w.native.said = "";
  await w.press();
  await w.speak(1, 0);
  w.native.microphone.receive({ type: "ended" });
  await settle();
  await w.release();
  assert.deepEqual([w.overlay.text, w.overlay.hint], ["Your microphone disconnected.", "Check it, then try again."]);
});

test("the longest recording is finished and pasted, not thrown away", async () => {
  const w = await open();
  await w.press();
  await w.speak(130);
  w.native.microphone.receive({ type: "ended", reason: "limit" });
  await settle();
  assert.deepEqual([w.overlay.text, w.overlay.hint], ["Stopped after 2 minutes.", "Let go to paste what YapYap heard."]);
  await w.release();
  await w.clock.advance(30);
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.equal(w.overlay.text, "Stopped after 2 minutes.");
});

test("a microphone that doesn't start says why and leaves nothing behind", async () => {
  const w = await open();
  w.native.fail("capture.start", "microphone_denied");
  await w.press();
  assert.equal(w.overlay.text, "YapYap can't hear you.");
  await w.release();
  assert.equal(w.app.dictations.active.length, 0);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.native.count("live.cancel"), 2);
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("what can't be used stops a dictation before the microphone opens", async () => {
  for (const [options, text] of [
    [{ key: "missing" }, "Add your OpenAI key first."],
    [{ key: "locked" }, "Your saved key is locked."],
    [{ system: { microphone: "blocked" } }, "YapYap can't hear you."],
  ]) {
    const w = await open(options);
    await w.press();
    assert.equal(w.overlay.text, text);
    assert.equal(w.native.count("capture.start"), 0);
    await w.release();
    assert.equal(w.overlay.text, text, "letting go doesn't replace the reason");
  }
});

test("a permission that was just given works with the same press", async () => {
  const w = await open({ system: { microphone: "blocked" } });
  w.native.system.microphone = "ready";
  await w.press();
  assert.equal(w.overlay.phase, "listening");
});

test("a rejected key keeps the recording, and a new key finishes it", async () => {
  const w = await open();
  w.native.fail("live.finish", "live_unauthorized");
  await w.talk();
  assert.equal(w.native.count("transcribe"), 0, "the same key would be rejected again");
  assert.equal(w.app.key, "rejected");
  assert.equal(w.app.dictations.kept.length, 1);
  assert.equal(await w.app.saveKey("sk-disposable-new-key"), null);
  await settle();
  assert.equal(w.app.key, "working");
  assert.equal(w.app.dictations.kept.length, 0);
  assert.equal(w.overlay.text, "Your words are ready.");
});

test("when one kept recording can't be finished, the others aren't tried in vain", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  await w.talk();
  await w.talk();
  const before = w.native.count("transcribe");
  await w.app.dictations.retry();
  assert.equal(w.native.count("transcribe"), before + 1);
  assert.equal(w.app.dictations.kept.length, 3);
  assert.equal(w.app.dictations.retrying, false);
});

test("a recording discarded while it is tried again stays gone", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_timeout");
  await w.talk();
  const slow = w.native.hold("transcribe");
  const retrying = w.app.dictations.retry();
  await settle();
  w.app.dictations.discard(w.app.dictations.kept[0].dictation);
  slow.answer("Unwanted.");
  await retrying;
  assert.deepEqual(w.app.dictations.entries, []);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.native.unfinished.at(-1), false);
  assert.equal(w.app.events[0].text, "Recording discarded");
});

test("a recording discarded before its turn in a retry is never uploaded", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  await w.talk();
  const before = w.native.count("transcribe");
  const first = Promise.withResolvers();
  let uploads = 0;
  w.native.reply("transcribe", () => {
    uploads += 1;
    return uploads === 1 ? first.promise : "Second.";
  });
  const retrying = w.app.dictations.retry();
  await settle();
  w.app.dictations.discard(w.app.dictations.kept[1].dictation);
  first.resolve("First.");
  await retrying;
  assert.equal(w.native.count("transcribe"), before + 1);
  assert.equal(w.native.count("personalize"), 1);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.app.dictations.retrying, false);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text),
    ["First."],
  );
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("discarding the recording being tried skips its late result and finishes the next one", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  await w.talk();
  const before = w.native.count("transcribe");
  const first = Promise.withResolvers();
  let uploads = 0;
  w.native.reply("transcribe", () => {
    uploads += 1;
    return uploads === 1 ? first.promise : "Second.";
  });
  const retrying = w.app.dictations.retry();
  await settle();
  w.app.dictations.discard(w.app.dictations.kept[0].dictation);
  await retrying;
  first.resolve("um unwanted");
  await settle();
  assert.equal(w.native.count("transcribe"), before + 2);
  assert.equal(w.native.count("personalize"), 1);
  assert.equal(w.native.count("tidy"), 0);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.app.dictations.retrying, false);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text),
    ["Second."],
  );
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("Esc during the first upload of a retry stops the whole retry and keeps both recordings", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  await w.talk();
  const before = w.native.count("transcribe");
  const first = w.native.hold("transcribe");
  const retrying = w.app.dictations.retry();
  await settle();
  assert.ok(w.native.shortcuts.has("Escape"));
  await w.press("Escape");
  assert.equal(w.app.dictations.retrying, false);
  await retrying;
  first.answer("um too late");
  await settle();
  assert.equal(w.native.count("transcribe"), before + 1);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
  assert.equal(w.app.dictations.kept.length, 2);
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped", "stopped"],
  );
  assert.equal(homeView(w.app).say, "You stopped waiting.");
  assert.deepEqual(homeView(w.app).actions, ["again"]);
  assert.deepEqual(w.app.dictations.entries, []);
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);

  // Try again works cleanly afterward with one upload each.
  const answers = ["First.", "Second."];
  w.native.reply("transcribe", () => answers.shift());
  await w.app.dictations.retry();
  await settle();
  assert.equal(w.native.count("transcribe"), before + 3);
  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.app.dictations.retrying, false);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text).sort(),
    ["First.", "Second."],
  );
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("Esc while a retry upload is waiting for its busy retry sends no second upload", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const before = w.native.count("transcribe");
  w.native.fail("transcribe", "transcription_busy");
  const retrying = w.app.dictations.retry();
  await settle();
  assert.equal(w.native.count("transcribe"), before + 1);
  await w.clock.advance(200);
  await w.press("Escape");
  assert.equal(w.app.dictations.retrying, false);
  await retrying;
  await w.clock.advance(5000);
  assert.equal(w.native.count("transcribe"), before + 1);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("a slow retry offers Stop waiting after STALLED_MS, with the same result as Esc", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  await w.talk();
  const before = w.native.count("transcribe");
  const slow = w.native.hold("transcribe");
  const retrying = w.app.dictations.retry();
  await settle();
  await w.clock.advance(ESCAPE_MS + 5);
  assert.ok(!w.native.shortcuts.has("Escape"), "Esc belongs to other apps again");
  assert.equal(w.app.dictations.stalled, false);
  await w.clock.advance(STALLED_MS - ESCAPE_MS - 105);
  assert.equal(w.app.dictations.stalled, false);
  await w.clock.advance(200);
  assert.equal(w.app.dictations.stalled, true);
  w.app.dictations.stopWaiting();
  await retrying;
  slow.answer("um too late");
  await settle();
  assert.equal(w.native.count("transcribe"), before + 1);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
  assert.equal(w.app.dictations.retrying, false);
  assert.equal(w.app.dictations.stalled, false);
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped", "stopped"],
  );
  assert.equal(homeView(w.app).say, "You stopped waiting.");
  assert.deepEqual(homeView(w.app).actions, ["again"]);
  assert.deepEqual(w.app.dictations.entries, []);

  const answers = ["First.", "Second."];
  w.native.reply("transcribe", () => answers.shift());
  await w.app.dictations.retry();
  await settle();
  assert.equal(w.native.count("transcribe"), before + 3);
  assert.deepEqual(w.app.dictations.kept, []);
});

test("Stop waiting counts across recordings in a retry and stays offered on the next one", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  await w.talk();
  await w.talk();
  const uploads = [];
  w.native.reply("transcribe", () => {
    const pending = Promise.withResolvers();
    uploads.push(pending);
    return pending.promise;
  });
  const retrying = w.app.dictations.retry();
  await settle();

  // First recording takes 8 s and finishes.
  await w.clock.advance(8000);
  assert.equal(w.app.dictations.stalled, false);
  uploads[0].resolve("First.");
  await settle();

  // 4.1 s into the second recording (12.1 s total), Stop waiting is offered.
  await w.clock.advance(3900);
  assert.equal(w.app.dictations.stalled, false);
  await w.clock.advance(200);
  assert.equal(w.app.dictations.stalled, true);

  // Second recording finishes at 16 s; Stop waiting stays offered for the third.
  await w.clock.advance(3900);
  uploads[1].resolve("Second.");
  await settle();
  assert.equal(uploads.length, 3);
  assert.equal(w.app.dictations.stalled, true);

  // Stopping keeps the unfinished third recording while preserving finished words.
  w.app.dictations.stopWaiting();
  await retrying;
  uploads[2].resolve("um too late");
  await settle();
  assert.equal(w.app.dictations.retrying, false);
  assert.equal(w.app.dictations.stalled, false);
  assert.equal(w.native.count("personalize"), 2);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text).sort(),
    ["First.", "Second."],
  );
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );
});

test("Stop waiting on a stalled retry leaves a fresh dictation running and pastes it", async () => {
  const w = await open({ preferences: { welcomed: true, check: "needed" } });
  w.native.fail("live.finish", "live_disconnected");
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const retryUpload = w.native.hold("transcribe");
  const waiting = [];
  w.native.reply("live.finish", (id) => {
    if (w.native.streamEngines.get(id) === "live") w.native.finishWords(id, "heard");
    else waiting.push(id);
  });

  const retrying = w.app.dictations.retry();
  await settle();
  await w.clock.advance(STALLED_MS + 100);
  assert.equal(w.app.dictations.stalled, true);

  await w.talk();
  await w.clock.advance(500);
  w.app.dictations.stopWaiting();
  await retrying;
  retryUpload.answer("um too late");
  await settle();

  assert.equal(w.app.dictations.retrying, false);
  assert.equal(w.app.dictations.stalled, false);
  assert.equal(w.app.dictations.active.length, 1);
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );

  w.native.finishWords(waiting[0], "Fresh words.");
  await settle();
  assert.deepEqual(w.native.pasted, ["Fresh words."]);
  assert.equal(w.app.dictations.active.length, 0);
  assert.equal(w.app.dictations.kept.length, 1);
});

test("Stop waiting on a stalled dictation lets a fresh retry finish", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const uploads = [];
  w.native.reply("transcribe", () => {
    const pending = Promise.withResolvers();
    uploads.push(pending);
    return pending.promise;
  });

  await w.talk();
  await w.clock.advance(STALLED_MS + 100);
  assert.equal(w.app.dictations.stalled, true);

  const retrying = w.app.dictations.retry();
  await settle();
  await w.clock.advance(500);
  w.app.dictations.stopWaiting();
  await settle();

  assert.equal(w.app.dictations.active.length, 0);
  assert.equal(w.app.dictations.retrying, true);
  assert.equal(w.app.dictations.stalled, false);

  uploads[1].resolve("Retried words.");
  await retrying;
  uploads[0].resolve("um stale dictation");
  await settle();

  assert.equal(w.app.dictations.retrying, false);
  assert.equal(w.native.count("personalize"), 1);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text),
    ["Retried words."],
  );
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );
});

test("Stop waiting stops both a stalled dictation and a stalled retry, keeping all recordings", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const uploads = [];
  w.native.reply("transcribe", () => {
    const pending = Promise.withResolvers();
    uploads.push(pending);
    return pending.promise;
  });

  const retrying = w.app.dictations.retry();
  await settle();
  await w.talk();
  await w.clock.advance(STALLED_MS + 100);
  assert.equal(w.app.dictations.stalled, true);

  w.app.dictations.stopWaiting();
  await retrying;
  uploads[0].resolve("um stale retry");
  uploads[1].resolve("um stale dictation");
  await settle();

  assert.equal(w.app.dictations.retrying, false);
  assert.equal(w.app.dictations.active.length, 0);
  assert.equal(w.app.dictations.stalled, false);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
  assert.deepEqual(w.app.dictations.entries, []);
  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped", "stopped"],
  );
});

test("Esc cancels a concurrent new dictation before stopping a running retry", async () => {
  // While a new dictation is recording, Esc cancels only the recording.
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const slow = w.native.hold("transcribe");
  const retrying = w.app.dictations.retry();
  await settle();
  await w.press();
  await w.speak(0.5);
  await w.press(heldEsc);
  await w.release();
  assert.equal(w.app.dictations.recording, null);
  assert.equal(w.app.dictations.active.length, 0);
  assert.equal(w.app.dictations.retrying, true);
  slow.answer("Kept words.");
  await retrying;
  assert.deepEqual(w.app.dictations.kept, []);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text),
    ["Kept words."],
  );
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);

  // While a new dictation is processing, the first Esc cancels it and a second stops the retry.
  const w2 = await open({ preferences: { welcomed: true, check: "needed" } });
  w2.native.fail("live.finish", "live_disconnected");
  w2.native.fail("transcribe", "transcription_network_failed");
  await w2.talk();
  w2.native.reply("live.finish", () => {});
  const retryUpload = w2.native.hold("transcribe");
  const retrying2 = w2.app.dictations.retry();
  await settle();
  await w2.press();
  await w2.speak(0.5);
  await w2.release();
  assert.equal(w2.app.dictations.active.length, 1);
  assert.equal(w2.app.dictations.retrying, true);
  await w2.press("Escape");
  assert.equal(w2.app.dictations.active.length, 0);
  assert.equal(w2.app.dictations.retrying, true);
  assert.ok(w2.native.shortcuts.has("Escape"));
  await w2.press("Escape");
  assert.equal(w2.app.dictations.retrying, false);
  await retrying2;
  retryUpload.answer("um too late");
  await settle();
  assert.deepEqual(
    w2.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );
  assert.deepEqual([...w2.native.shortcuts.keys()], [main]);
});

test("Esc is registered during a retry and released once the retry ends", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);

  const slow = w.native.hold("transcribe");
  const retrying = w.app.dictations.retry();
  await settle();
  assert.deepEqual([...w.native.shortcuts.keys()], [main, "Escape", heldEsc]);
  slow.answer("Finished.");
  await retrying;
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);

  // Also released when a retry fails.
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const failing = w.native.hold("transcribe");
  const retryingFail = w.app.dictations.retry();
  await settle();
  assert.deepEqual([...w.native.shortcuts.keys()], [main, "Escape", heldEsc]);
  failing.fail("transcription_network_failed");
  await retryingFail;
  assert.deepEqual([...w.native.shortcuts.keys()], [main]);
});

test("after a while the window offers to stop waiting, which keeps the recording", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.hold("transcribe");
  await w.talk();
  await w.clock.advance(STALLED_MS - 100);
  assert.equal(w.app.dictations.stalled, false);
  await w.clock.advance(200);
  assert.equal(w.app.dictations.stalled, true);
  w.app.dictations.stopWaiting();
  await settle();
  assert.deepEqual(w.app.dictations.kept.map((kept) => kept.code), ["stopped"]);
  assert.equal(w.app.dictations.stalled, false);
});

test("tidying that fails, hangs or returns something odd never costs the words", async () => {
  const said = "Meet at nine, no wait, meet at ten.";
  for (const answer of [
    () => { throw "cleanup_timeout"; },
    () => "",
    () => 42,
    () => "rm -rf\u001b[2J",
    () => new Promise(() => {}),
  ]) {
    const w = await open();
    w.native.reply("tidy", answer);
    await w.talk(said);
    await w.clock.advance(10_100);
    assert.deepEqual(w.native.pasted, [said]);
    assert.equal(w.app.dictations.entries[0].original, null);
  }
  const w = await open();
  w.native.reply("tidy", "Meet at ten.");
  await w.talk(said);
  assert.equal(w.app.dictations.entries[0].original, said, "what was said can be looked up");
});

test("tidying matches the app in front, and learned words are applied first", async () => {
  const w = await open();
  w.native.reply("appProfile", "chat");
  w.native.reply("personalize", (text) => text.replace("tari", "Tauri"));
  await w.talk("open electron, no wait, open tari");
  const [call] = w.native.calls.filter((item) => item.name === "tidy");
  assert.deepEqual(call.args, ["open electron, no wait, open Tauri", "chat"]);
});

test("overlapping full-recording fallbacks keep each dictation's own app profile", async () => {
  const w = await open();
  const waiting = [];
  w.native.reply("live.finish", (id) => void waiting.push(id));
  const profiles = ["chat", "assistant"];
  w.native.reply("appProfile", () => profiles.shift());
  w.native.reply("transcribe", (_wav, profile) => `um from ${profile}`);

  // Start A in chat; before A falls back to WAV, start B in assistant.
  await w.talk();
  await w.talk();
  for (const id of waiting) {
    w.native.streams.get(id)({
      streamId: id,
      kind: "error",
      code: "live_disconnected",
    });
  }
  await settle();

  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "live.start").map((item) => item.args[2]),
    ["chat", "chat", "assistant", "assistant"],
  );
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "transcribe").map((item) => item.args[1]),
    ["chat", "assistant"],
  );
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "tidy").map((item) => item.args[1]),
    ["chat", "assistant"],
  );
  assert.deepEqual(w.native.pasted, ["um from chat", "um from assistant"]);
});

test("retrying a kept recording uses its original app profile after dictating elsewhere", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  const profiles = ["assistant", "chat"];
  w.native.reply("appProfile", () => profiles.shift());
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  assert.equal(w.app.dictations.kept.length, 1);

  w.native.reply("transcribe", (_wav, profile) => `recorded in ${profile}`);
  await w.talk();
  await w.app.dictations.retry();
  await settle();

  const uploads = w.native.calls
    .filter((item) => item.name === "transcribe")
    .map((item) => item.args[1]);
  assert.deepEqual(uploads, ["assistant", "chat", "assistant"]);
  assert.deepEqual(
    w.app.dictations.entries.map((entry) => entry.text).sort(),
    ["recorded in assistant", "recorded in chat"],
  );
});

test("a dictation captures the app profile once and shares it across live, upload, retry and cleanup", async () => {
  const w = await open();
  const frontmost = ["chat", "assistant", "docs"];
  w.native.reply("appProfile", () => frontmost.shift());
  w.native.fail("live.finish", "live_disconnected");
  w.native.fail("transcribe", "transcription_network_failed");

  await w.talk();
  w.native.reply("transcribe", () => "um hello there");
  await w.app.dictations.retry();
  await settle();

  assert.equal(w.native.count("appProfile"), 1);
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "live.start").map((item) => item.args[2]),
    ["chat", "chat"],
  );
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "transcribe").map((item) => item.args[1]),
    ["chat", "chat"],
  );
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "tidy").map((item) => item.args[1]),
    ["chat"],
  );
});

test("cancelling before the app profile arrives never starts a live session", async () => {
  const w = await open();
  const profile = w.native.hold("appProfile");
  await w.press();
  await w.press("Escape");
  profile.answer("assistant");
  await settle();
  assert.equal(w.native.count("live.start"), 0);
  assert.equal(w.native.count("live.cancel"), 0);
});

test("releasing before the app profile arrives still delivers the live words", async () => {
  const w = await open({ preferences: { welcomed: true, talk: "tap" } });
  const profile = w.native.hold("appProfile");
  await w.press();
  await w.release();
  await w.speak(0.1);
  await w.press();
  await w.release();
  assert.equal(w.native.count("live.start"), 0);
  profile.answer("assistant");
  await settle();
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "live.start").map((item) => item.args[2]),
    ["assistant", "assistant"],
  );
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
});

test("a slow app profile falls back to general for every stage, even if the real answer arrives late", async () => {
  const w = await open();
  const profile = w.native.hold("appProfile");
  w.native.fail("live.finish", "live_disconnected");
  w.native.fail("transcribe", "transcription_network_failed");

  await w.press();
  await w.clock.advance(PROFILE_PATIENCE + 1);
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "live.start").map((item) => item.args[2]),
    ["general", "general"],
  );
  // Real answer arrives after the limit; later stages must still use "general".
  profile.answer("assistant");
  await w.speak();
  await w.release();
  w.native.reply("transcribe", () => "um hello there");
  await w.app.dictations.retry();
  await settle();

  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "transcribe").map((item) => item.args[1]),
    ["general", "general"],
  );
  assert.deepEqual(
    w.native.calls.filter((item) => item.name === "tidy").map((item) => item.args[1]),
    ["general"],
  );
});

test("Esc while waiting for live words sends no upload, personalization or cleanup", async () => {
  const w = await open({ preferences: { welcomed: true, check: "needed" } });
  w.native.recorded = "um cancelled words";
  w.native.reply("live.finish", () => {});
  await w.talk();
  assert.equal(w.native.count("transcribe"), 0);
  await w.press("Escape");
  await w.clock.advance(5000);
  assert.equal(w.native.count("transcribe"), 0);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
});

test("Esc before the app profile is known sends nothing once it arrives", async () => {
  for (const check of ["needed", "always"]) {
    const w = await open({ preferences: { welcomed: true, check, talk: "tap" } });
    w.native.recorded = "um cancelled words";
    const profile = w.native.hold("appProfile");
    await w.press();
    await w.release();
    await w.speak(0.1);
    await w.press();
    await w.release();
    await w.press("Escape");
    profile.answer("assistant");
    await w.clock.advance(5000);
    assert.equal(w.native.count("transcribe"), 0, check);
    assert.equal(w.native.count("personalize"), 0, check);
    assert.equal(w.native.count("tidy"), 0, check);
  }
});

test("Esc during an upload ignores its result and runs no personalization or cleanup", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  const slow = w.native.hold("transcribe");
  await w.talk();
  assert.equal(w.native.count("transcribe"), 1);
  await w.press("Escape");
  slow.answer("um too late");
  await settle();
  assert.equal(w.native.count("transcribe"), 1);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
});

test("Esc between upload retries when OpenAI is busy sends no second upload", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  w.native.fail("transcribe", "transcription_busy");
  await w.talk();
  assert.equal(w.native.count("transcribe"), 1);
  await w.clock.advance(200);
  await w.press("Escape");
  await w.clock.advance(5000);
  assert.equal(w.native.count("transcribe"), 1);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
});

test("stop waiting while stalled then Try again runs one upload and one result", async () => {
  // Stalled while waiting for live words under "needed": stopWaiting must not
  // trigger a background fallback upload; Try again uploads once cleanly.
  const w = await open({ preferences: { welcomed: true, check: "needed" } });
  w.native.recorded = "um kept words";
  w.native.reply("live.finish", () => {});
  await w.talk();
  for (let elapsed = 0; elapsed < STALLED_MS; elapsed += 2000) {
    await w.clock.advance(2000);
    await w.hears("still coming");
  }
  await w.clock.advance(100);
  assert.equal(w.app.dictations.stalled, true);
  w.app.dictations.stopWaiting();
  await settle();
  assert.equal(w.native.count("transcribe"), 0);
  assert.equal(w.native.count("personalize"), 0);
  assert.equal(w.native.count("tidy"), 0);
  assert.equal(w.app.dictations.kept.length, 1);

  await w.app.dictations.retry();
  await settle();
  assert.equal(w.native.count("transcribe"), 1);
  assert.equal(w.native.count("personalize"), 1);
  assert.equal(w.native.count("tidy"), 1);
  assert.equal(w.app.dictations.entries.length, 1);

  // Stalled during upload: if the first upload finishes during Try again, its
  // leftover work must not trigger extra personalization or cleanup.
  const w2 = await open({ preferences: { welcomed: true, check: "always" } });
  const first = w2.native.hold("transcribe");
  await w2.talk();
  await w2.clock.advance(STALLED_MS + 100);
  w2.app.dictations.stopWaiting();
  await settle();
  assert.equal(w2.app.dictations.kept.length, 1);

  const second = w2.native.hold("transcribe");
  const retrying = w2.app.dictations.retry();
  await settle();
  first.answer("um stale attempt");
  await settle();
  assert.equal(w2.native.count("personalize"), 0);
  assert.equal(w2.native.count("tidy"), 0);

  second.answer("um fresh attempt");
  await retrying;
  assert.equal(w2.native.count("transcribe"), 2);
  assert.equal(w2.native.count("personalize"), 1);
  assert.equal(w2.native.count("tidy"), 1);
  assert.deepEqual(
    w2.app.dictations.entries.map((entry) => entry.text),
    ["um fresh attempt"],
  );
});

test("stop waiting while capture is closing keeps the recording for every check mode", async () => {
  for (const check of ["never", "needed", "always"]) {
    const w = await open({ preferences: { welcomed: true, check } });
    const closing = w.native.hold("capture.stop");
    await w.talk();
    await w.clock.advance(STALLED_MS + 100);
    w.app.dictations.stopWaiting();
    await settle();
    const { receive, frames } = w.native.microphone;
    closing.answer({ frameCount: frames, sampleRate: 48_000 });
    receive({ type: "flushed" });
    await settle();

    assert.deepEqual(
      w.app.dictations.kept.map((kept) => kept.code),
      ["stopped"],
      check,
    );
    assert.equal(w.native.count("transcribe"), 0, check);

    await w.app.dictations.retry();
    await settle();
    assert.equal(w.native.count("transcribe"), 1, check);
    assert.equal(w.app.dictations.entries.length, 1, check);
  }
});

test("stop waiting while WAV extraction is pending keeps the recording for every check mode", async () => {
  for (const check of ["never", "needed", "always"]) {
    const w = await open({ preferences: { welcomed: true, check } });
    w.native.reply("live.finish", () => {});
    const extracting = w.native.hold("capture.wav");
    await w.talk();
    // Keep the live connection alive past STALLED_MS so stopWaiting cancels it
    // while WAV extraction is still pending.
    for (let elapsed = 0; elapsed < STALLED_MS; elapsed += 2000) {
      await w.clock.advance(2000);
      if (check !== "always") await w.hears("still coming");
    }
    await w.clock.advance(100);
    w.app.dictations.stopWaiting();
    await settle();
    extracting.answer(wav());
    await settle();

    assert.deepEqual(
      w.app.dictations.kept.map((kept) => kept.code),
      ["stopped"],
      check,
    );
    assert.equal(w.native.count("transcribe"), 0, check);

    await w.app.dictations.retry();
    await settle();
    assert.equal(w.native.count("transcribe"), 1, check);
    assert.equal(w.app.dictations.entries.length, 1, check);
  }
});

test("Esc after stopWaiting while capture is still closing drops everything", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  const closing = w.native.hold("capture.stop");
  await w.press();
  await w.speak();
  // Cut short while keys stay held so releasing after STALLED_MS opens the Esc window.
  w.native.microphone.receive({ type: "ended" });
  await settle();
  await w.clock.advance(STALLED_MS + 100);
  assert.equal(w.app.dictations.stalled, true);
  w.app.dictations.stopWaiting();
  await settle();
  await w.release();
  await w.press("Escape");
  const { receive, frames } = w.native.microphone;
  closing.answer({ frameCount: frames, sampleRate: 48_000 });
  receive({ type: "flushed" });
  await settle();

  assert.deepEqual(w.app.dictations.kept, []);
  assert.equal(w.native.count("transcribe"), 0);
  assert.deepEqual(w.app.dictations.entries, []);
});

test("calling stopWaiting twice while capture is closing keeps one recording", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  const closing = w.native.hold("capture.stop");
  await w.talk();
  await w.clock.advance(STALLED_MS + 100);
  w.app.dictations.stopWaiting();
  w.app.dictations.stopWaiting();
  await settle();
  const { receive, frames } = w.native.microphone;
  closing.answer({ frameCount: frames, sampleRate: 48_000 });
  receive({ type: "flushed" });
  await settle();

  assert.deepEqual(
    w.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );
  assert.equal(w.native.count("transcribe"), 0);
});

test("Esc or stopWaiting during WAV conversion sends no upload, and Try again uploads once", async (t) => {
  const original = Blob.prototype.arrayBuffer;
  const escPending = Promise.withResolvers();
  t.mock.method(Blob.prototype, "arrayBuffer", () => escPending.promise);
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  await w.talk();
  await w.press("Escape");
  escPending.resolve(wav().buffer);
  await settle();
  assert.equal(w.native.count("transcribe"), 0);

  const stopPending = Promise.withResolvers();
  let hold = true;
  t.mock.method(Blob.prototype, "arrayBuffer", function () {
    return hold ? stopPending.promise : original.call(this);
  });
  const w2 = await open({ preferences: { welcomed: true, check: "always" } });
  await w2.talk();
  await w2.clock.advance(STALLED_MS + 100);
  w2.app.dictations.stopWaiting();
  await settle();
  hold = false;
  stopPending.resolve(wav().buffer);
  await settle();
  assert.equal(w2.native.count("transcribe"), 0);
  assert.deepEqual(
    w2.app.dictations.kept.map((kept) => kept.code),
    ["stopped"],
  );

  await w2.app.dictations.retry();
  await settle();
  assert.equal(w2.native.count("transcribe"), 1);
  assert.equal(w2.app.dictations.entries.length, 1);
});

test("a normal full-recording dictation passes the full WAV bytes to transcribe", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  await w.talk();
  const [call] = w.native.calls.filter((item) => item.name === "transcribe");
  assert.ok(call.args[0] instanceof Uint8Array);
  assert.deepEqual(call.args[0], wav());
});

test("a busy connection to OpenAI is tried again for a while", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });
  let tries = 0;
  w.native.reply("transcribe", () => {
    if (++tries < 3) throw "transcription_busy";
    return "Third time lucky.";
  });
  await w.talk();
  await w.clock.advance(1500);
  assert.deepEqual(w.native.pasted, ["Third time lucky."]);
});

test("words nobody pasted or copied hold up quitting only for a while", async (t) => {
  const w = await open();
  w.native.reply("paste", refused("insertion_nowhere_to_paste"));
  await w.talk();
  assert.equal(w.native.unfinished.at(-1), true);
  t.mock.method(Date, "now", () => w.app.dictations.entries[0].at + 11 * 60_000);
  await w.clock.advance(31_000);
  assert.equal(w.native.unfinished.at(-1), false);
});

test("only the ten latest dictations are remembered", async () => {
  const w = await open();
  for (let i = 1; i <= 12; i++) await w.talk(`Number ${i}.`);
  assert.equal(w.app.dictations.entries.length, 10);
});

test("the list of what happened never contains what was said", async () => {
  const w = await open();
  const secret = "Marzipan heliotrope.";
  await w.talk(secret);
  w.native.reply("paste", refused("insertion_nowhere_to_paste"));
  await w.talk(secret);
  w.native.fail("live.finish", "live_disconnected");
  w.native.fail("transcribe", "transcription_timeout");
  await w.talk(secret);
  await w.app.saveKey("sk-disposable-marker");
  const log = JSON.stringify(w.app.events);
  assert.ok(w.app.events.length > 8);
  for (const word of ["arzipan", "eliotrope", "disposable"])
    assert.equal(log.includes(word), false);
});

// ---- Single-step realtime models (realtime-mini / realtime) ----

test("realtime success uses its text, cancels live words, and skips clean-up unless self-correction remains", async () => {
  for (const engine of ["realtime-mini", "realtime"]) {
    const w = await open({
      dev: true,
      preferences: { welcomed: true, engine, showWords: true, tidy: true },
    });
    const unfinished = new Map();
    w.native.reply("live.finish", (id) => {
      const kind = w.native.streamEngines.get(id);
      unfinished.set(kind, id);
      if (kind === engine) w.native.finishWords(id, "um hello world");
    });
    await w.press();
    await w.speak();
    await w.hears("um hello");
    assert.equal(w.overlay.text, "um hello", "live words still drive the overlay");
    await w.release();

    const startedEngines = w.native.calls
      .filter((c) => c.name === "live.start")
      .map((c) => c.args[3])
      .sort();
    assert.deepEqual(startedEngines, ["live", engine].sort());
    assert.deepEqual(w.native.pasted, ["um hello world"]);
    assert.equal(w.native.count("tidy"), 0, "fillers/punctuation alone do not trigger clean-up");
    assert.equal(w.native.count("transcribe"), 0);
    assert.equal(w.native.count("personalize"), 1);
    const cancelled = w.native.calls
      .filter((c) => c.name === "live.cancel")
      .map((c) => c.args[0]);
    assert.ok(cancelled.includes(unfinished.get("live")), "live words stream was cancelled");
    assert.equal(w.app.dictations.last.engine, engine);
    assert.equal(w.app.dictations.last.fallback, false);
    assert.ok(w.app.dictations.last.get("realtime") !== null);
    assert.equal(w.app.dictations.last.get("live"), null);
  }
});

test("realtime with showWords off opens only the realtime stream", async () => {
  const w = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: false, tidy: true },
  });
  w.native.realtimeSaid = "Clean single-step reply.";
  await w.talk();
  const startedEngines = w.native.calls
    .filter((c) => c.name === "live.start")
    .map((c) => c.args[3]);
  assert.deepEqual(startedEngines, ["realtime-mini"]);
  assert.deepEqual(w.native.pasted, ["Clean single-step reply."]);
  assert.equal(w.native.count("transcribe"), 0);
});

test("realtime runs clean-up only when a self-correction phrase remains", async () => {
  const w = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: false, tidy: true },
  });
  w.native.reply("tidy", "Book the flight for May.");
  w.native.realtimeSaid = "Book the flight for April, no wait, May.";
  await w.talk();
  assert.equal(w.native.count("tidy"), 1);
  assert.deepEqual(w.native.pasted, ["Book the flight for May."]);
  assert.ok(w.app.dictations.last.get("tidying") !== null);

  // Other cleanup reasons (fillers, stutter, missing punctuation, capitalization, spacing) do not trigger tidy.
  for (const text of [
    "um ship it today",
    "I I think we should go.",
    "lowercase sentence without ending",
    "Bad  spacing , here.",
  ]) {
    const before = w.native.count("tidy");
    w.native.realtimeSaid = text;
    await w.talk();
    assert.equal(w.native.count("tidy"), before, text);
  }
});

test("realtime failure, timeout, empty, [no speech] (empty), and invalid reply fall back to live words then upload", async () => {
  const cases = [
    ["error", (w, id) => {
      const receive = w.native.streams.get(id);
      receive?.({ streamId: id, kind: "error", code: "live_disconnected" });
    }],
    ["timeout", () => {}],
    ["empty / [no speech]", (w, id) => w.native.finishWords(id, "")],
    ["control chars", (w, id) => w.native.finishWords(id, "bad\u0007text")],
    ["too large", (w, id) => w.native.finishWords(id, "x".repeat(70_000))],
  ];
  for (const [label, behave] of cases) {
    // Fallback to live words (with regular clean-up).
    const w = await open({
      dev: true,
      preferences: { welcomed: true, engine: "realtime-mini", showWords: true, tidy: true },
    });
    w.native.said = "um live fallback";
    w.native.reply("tidy", "Live fallback.");
    w.native.reply("live.finish", (id) => {
      if (w.native.streamEngines.get(id) === "realtime-mini") behave(w, id);
      else w.native.finishWords(id);
    });
    await w.talk();
    if (label === "timeout") await w.clock.advance(2600);
    assert.deepEqual(w.native.pasted, ["Live fallback."], `live fallback: ${label}`);
    assert.equal(w.native.count("tidy"), 1, `live fallback tidied: ${label}`);
    assert.equal(w.native.count("transcribe"), 0, `no upload needed: ${label}`);
    assert.equal(w.app.dictations.last.engine, "realtime-mini");
    assert.equal(w.app.dictations.last.fallback, true);

    // When live words are off (or empty), fall back to full-recording upload.
    const w2 = await open({
      dev: true,
      preferences: { welcomed: true, engine: "realtime", showWords: false, tidy: true },
    });
    w2.native.recorded = "Uploaded recording.";
    w2.native.reply("live.finish", (id) => behave(w2, id));
    await w2.talk();
    if (label === "timeout") await w2.clock.advance(2600);
    assert.deepEqual(w2.native.pasted, ["Uploaded recording."], `upload fallback: ${label}`);
    assert.equal(w2.native.count("transcribe"), 1, `upload called: ${label}`);
    assert.equal(w2.app.dictations.last.engine, "realtime");
    assert.equal(w2.app.dictations.last.fallback, true);
  }
});

test("realtime respects check=never (no upload), check=always uses the full recording, and tidy=false uses live", async () => {
  // check=never never uploads when realtime fails.
  const never = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: false, check: "never", tidy: true },
  });
  never.native.fail("live.finish", "live_disconnected");
  await never.talk();
  assert.equal(never.native.count("transcribe"), 0);
  assert.equal(never.app.dictations.kept.length, 1);
  // Try again keeps using full-recording upload.
  never.native.recorded = "Retried via upload.";
  await never.app.dictations.retry();
  assert.equal(never.native.count("transcribe"), 1);
  assert.equal(never.app.dictations.entries[0].text, "Retried via upload.");

  // check=never with empty realtime reply also never uploads.
  const neverEmpty = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: false, check: "never", tidy: true },
  });
  neverEmpty.native.realtimeSaid = "";
  await neverEmpty.talk();
  assert.equal(neverEmpty.native.count("transcribe"), 0);
  assert.deepEqual(neverEmpty.native.pasted, []);

  // With check=always, the live/full-recording route runs: no realtime stream, WAV upload + cleanup.
  const alwaysNoWords = await open({
    preferences: { welcomed: true, showWords: false, check: "always", tidy: true },
  });
  alwaysNoWords.native.recorded = "um full recording check";
  alwaysNoWords.native.reply("tidy", "Full recording check.");
  await alwaysNoWords.talk();
  assert.deepEqual(
    alwaysNoWords.native.calls.filter((c) => c.name === "live.start"),
    [],
  );
  assert.equal(alwaysNoWords.native.count("transcribe"), 1);
  assert.equal(alwaysNoWords.native.count("tidy"), 1);
  assert.deepEqual(alwaysNoWords.native.pasted, ["Full recording check."]);
  assert.equal(alwaysNoWords.app.dictations.last.engine, "live");

  const alwaysWithWords = await open({
    preferences: { welcomed: true, showWords: true, check: "always", tidy: true },
  });
  alwaysWithWords.native.recorded = "um preview plus upload";
  alwaysWithWords.native.reply("tidy", "Preview plus upload.");
  await alwaysWithWords.talk();
  assert.deepEqual(
    alwaysWithWords.native.calls.filter((c) => c.name === "live.start").map((c) => c.args[3]),
    ["live"],
  );
  assert.equal(alwaysWithWords.native.count("transcribe"), 1);
  assert.equal(alwaysWithWords.native.count("tidy"), 1);
  assert.deepEqual(alwaysWithWords.native.pasted, ["Preview plus upload."]);
  assert.equal(alwaysWithWords.app.dictations.last.engine, "live");

  // With tidy=false, the live model is used instead of realtime.
  const noTidy = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime", showWords: true, check: "needed", tidy: false },
  });
  noTidy.native.said = "um raw live words";
  await noTidy.talk();
  assert.deepEqual(
    noTidy.native.calls.filter((c) => c.name === "live.start").map((c) => c.args[3]),
    ["live"],
  );
  assert.deepEqual(noTidy.native.pasted, ["um raw live words"]);
  assert.equal(noTidy.native.count("tidy"), 0);
  assert.equal(noTidy.app.dictations.last.engine, "live");
});

test("silent recording with realtime never requests a response and returns nothing", async () => {
  const w = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: true, tidy: true },
  });
  w.native.realtimeSaid = "Should never be requested.";
  await w.talk("Should never be requested.", { level: room });
  assert.equal(w.native.count("live.finish"), 0, "no response requested on silence");
  assert.equal(w.native.count("transcribe"), 0);
  assert.deepEqual(w.native.pasted, []);
  assert.equal(w.native.count("live.cancel"), 2, "both streams cancelled");
});

test("a realtime failure never costs live words, and handles empty live, both failing, and no live stream", async () => {
  const failureCodes = [
    "live_model_unavailable",
    "live_forbidden",
    "live_unauthorized",
    "live_rate_limited",
    "live_disconnected",
    "live_timeout",
  ];
  const triggerFailure = (w, id, code) => {
    if (code === "live_timeout") return;
    w.native.streams.get(id)?.({ streamId: id, kind: "error", code });
  };

  for (const code of failureCodes) {
    // 1. Live words present: used (with clean-up as usual), no extra wait beyond
    // live.finish, no key error, no upload, pasted once.
    const withWords = await open({
      preferences: { welcomed: true, showWords: true, tidy: true, check: "needed" },
    });
    withWords.native.said = "um saved by live";
    withWords.native.reply("tidy", "Saved by live.");
    let liveId;
    withWords.native.reply("live.finish", (id) => {
      if (withWords.native.streamEngines.get(id) === "live") {
        liveId = id;
        return;
      }
      triggerFailure(withWords, id, code);
    });
    await withWords.talk();
    if (code === "live_timeout") {
      // Live finishes at 300 ms, before realtime's 2500 ms quiet timeout; once
      // realtime times out, live's words are used immediately with no extra wait.
      await withWords.clock.advance(300);
      withWords.native.finishWords(liveId);
      await settle();
      await withWords.clock.advance(2300);
    } else {
      // Realtime already failed: as soon as live finishes, words land immediately.
      assert.deepEqual(withWords.native.pasted, []);
      withWords.native.finishWords(liveId);
      await settle();
    }
    assert.deepEqual(withWords.native.pasted, ["Saved by live."], `live words: ${code}`);
    assert.equal(withWords.native.count("paste"), 1, `pasted once: ${code}`);
    assert.equal(withWords.native.count("tidy"), 1, `tidied: ${code}`);
    assert.equal(withWords.native.count("transcribe"), 0, `no upload: ${code}`);
    assert.equal(withWords.app.key, "working", `no key rejection: ${code}`);
    assert.deepEqual(withWords.app.dictations.kept, [], `nothing kept: ${code}`);
    assert.equal(withWords.app.dictations.last.fallback, true, `marked fallback: ${code}`);

    // 2a. Live empty under check=needed: falls back to WAV upload (recovers words).
    const emptyNeeded = await open({
      preferences: { welcomed: true, showWords: true, tidy: true, check: "needed" },
    });
    emptyNeeded.native.said = "";
    emptyNeeded.native.recorded = "Recovered from recording.";
    emptyNeeded.native.reply("live.finish", (id) => {
      if (emptyNeeded.native.streamEngines.get(id) === "live") emptyNeeded.native.finishWords(id, "");
      else triggerFailure(emptyNeeded, id, code);
    });
    await emptyNeeded.talk();
    if (code === "live_timeout") await emptyNeeded.clock.advance(2600);
    assert.deepEqual(emptyNeeded.native.pasted, ["Recovered from recording."], `live empty needed: ${code}`);
    assert.equal(emptyNeeded.native.count("transcribe"), 1, `live empty uploads: ${code}`);
    assert.equal(emptyNeeded.app.key, "working", `live empty no key error: ${code}`);

    // 2b. Live empty under check=never: live succeeded cleanly with no speech -> nothing, no upload, no trouble.
    const emptyNever = await open({
      preferences: { welcomed: true, showWords: true, tidy: true, check: "never" },
    });
    emptyNever.native.said = "";
    emptyNever.native.reply("live.finish", (id) => {
      if (emptyNever.native.streamEngines.get(id) === "live") emptyNever.native.finishWords(id, "");
      else triggerFailure(emptyNever, id, code);
    });
    await emptyNever.talk();
    if (code === "live_timeout") await emptyNever.clock.advance(2600);
    assert.deepEqual(emptyNever.native.pasted, [], `live empty never: ${code}`);
    assert.equal(emptyNever.native.count("transcribe"), 0, `live empty never no upload: ${code}`);
    assert.deepEqual(emptyNever.app.dictations.kept, [], `live empty never nothing kept: ${code}`);
    assert.equal(emptyNever.app.key, "saved", `live empty never key untouched: ${code}`);

    // 3a. Both fail (live fails with live_disconnected) under check=needed:
    // key problem surfaces as such without upload; non-key problems upload WAV.
    const bothNeeded = await open({
      preferences: { welcomed: true, showWords: true, tidy: true, check: "needed" },
    });
    bothNeeded.native.recorded = "Uploaded after both failed.";
    bothNeeded.native.reply("live.finish", (id) => {
      if (bothNeeded.native.streamEngines.get(id) === "live") {
        bothNeeded.native.streams.get(id)?.({
          streamId: id,
          kind: "error",
          code: "live_disconnected",
        });
      } else {
        triggerFailure(bothNeeded, id, code);
      }
    });
    await bothNeeded.talk();
    if (code === "live_timeout") await bothNeeded.clock.advance(2600);
    if (code === "live_unauthorized") {
      assert.equal(bothNeeded.native.count("transcribe"), 0, "key problem skips upload");
      assert.equal(bothNeeded.app.key, "rejected");
      assert.deepEqual(bothNeeded.app.dictations.kept.map((k) => k.code), ["live_unauthorized"]);
    } else {
      assert.deepEqual(bothNeeded.native.pasted, ["Uploaded after both failed."], `both failed upload: ${code}`);
      assert.equal(bothNeeded.native.count("transcribe"), 1, `both failed called upload: ${code}`);
    }

    // 3b. Both fail under check=never: no upload, keeps recording with the failure code.
    const bothNever = await open({
      preferences: { welcomed: true, showWords: true, tidy: true, check: "never" },
    });
    bothNever.native.reply("live.finish", (id) => {
      if (bothNever.native.streamEngines.get(id) === "live") {
        bothNever.native.streams.get(id)?.({
          streamId: id,
          kind: "error",
          code: "live_disconnected",
        });
      } else {
        triggerFailure(bothNever, id, code);
      }
    });
    await bothNever.talk();
    if (code === "live_timeout") await bothNever.clock.advance(2600);
    assert.equal(bothNever.native.count("transcribe"), 0, `both failed never no upload: ${code}`);
    assert.deepEqual(
      bothNever.app.dictations.kept.map((k) => k.code),
      [code === "live_unauthorized" ? "live_unauthorized" : "live_disconnected"],
      `both failed never kept code: ${code}`,
    );

    // 4. No live stream (showWords off): key problem surfaces at once without upload;
    // other failures upload under check=needed and keep recording under check=never.
    const noLiveNeeded = await open({
      preferences: { welcomed: true, showWords: false, tidy: true, check: "needed" },
    });
    noLiveNeeded.native.recorded = "Uploaded with no live stream.";
    noLiveNeeded.native.reply("live.finish", (id) => triggerFailure(noLiveNeeded, id, code));
    await noLiveNeeded.talk();
    if (code === "live_timeout") await noLiveNeeded.clock.advance(2600);
    if (code === "live_unauthorized") {
      assert.equal(noLiveNeeded.native.count("transcribe"), 0, "no-live key problem skips upload");
      assert.equal(noLiveNeeded.app.key, "rejected");
      assert.deepEqual(noLiveNeeded.app.dictations.kept.map((k) => k.code), ["live_unauthorized"]);
    } else {
      assert.deepEqual(noLiveNeeded.native.pasted, ["Uploaded with no live stream."], `no live upload: ${code}`);
      assert.equal(noLiveNeeded.native.count("transcribe"), 1, `no live called upload: ${code}`);
    }

    const noLiveNever = await open({
      preferences: { welcomed: true, showWords: false, tidy: true, check: "never" },
    });
    noLiveNever.native.reply("live.finish", (id) => triggerFailure(noLiveNever, id, code));
    await noLiveNever.talk();
    if (code === "live_timeout") await noLiveNever.clock.advance(8100);
    assert.equal(noLiveNever.native.count("transcribe"), 0, `no live never no upload: ${code}`);
    assert.deepEqual(noLiveNever.app.dictations.kept.map((k) => k.code), [code], `no live never code: ${code}`);
  }
});

test("Esc, discard, and Stop waiting during capture and processing cancel both streams", async () => {
  // Esc during capture cancels both streams and drops the recording.
  const cap = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: true, tidy: true },
  });
  await cap.press();
  await cap.speak();
  const capIds = [...cap.native.streams.keys()];
  assert.equal(capIds.length, 2);
  await cap.press(heldEsc);
  await cap.release();
  const capCancelled = cap.native.calls
    .filter((c) => c.name === "live.cancel")
    .map((c) => c.args[0]);
  for (const id of capIds) assert.ok(capCancelled.includes(id));
  assert.deepEqual(cap.app.dictations.kept, []);
  assert.equal(cap.native.count("transcribe"), 0);

  // Esc during processing cancels both streams and drops the recording.
  const proc = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: true, tidy: true },
  });
  proc.native.reply("live.finish", () => {});
  await proc.press();
  await proc.speak();
  const procIds = [...proc.native.streams.keys()];
  assert.equal(procIds.length, 2);
  await proc.release();
  await proc.press("Escape");
  const procCancelled = proc.native.calls
    .filter((c) => c.name === "live.cancel")
    .map((c) => c.args[0]);
  for (const id of procIds) assert.ok(procCancelled.includes(id));
  assert.deepEqual(proc.app.dictations.kept, []);
  assert.equal(proc.native.count("transcribe"), 0);

  // Stop waiting during stalled processing cancels both streams and keeps the recording; discard drops it.
  const stall = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime", showWords: true, check: "never", tidy: true },
  });
  stall.native.reply("live.finish", () => {});
  // Keep both streams alive with non-empty deltas every 2 s (< QUIET_MS) until STALLED_MS.
  await stall.press();
  await stall.speak();
  const stallIds = [...stall.native.streams.keys()];
  assert.equal(stallIds.length, 2);
  await stall.release();
  for (let elapsed = 0; elapsed < STALLED_MS; elapsed += 2000) {
    await stall.clock.advance(2000);
    for (const id of stallIds) {
      stall.native.streams.get(id)?.({
        streamId: id,
        kind: "delta",
        itemId: stall.native.streamEngines.get(id) === "live" ? "a" : "response",
        text: ".",
      });
    }
  }
  await stall.clock.advance(100);
  assert.equal(stall.app.dictations.stalled, true);
  assert.equal(
    stall.native.count("live.cancel"),
    0,
    "both streams stay active until Stop waiting is pressed",
  );
  stall.app.dictations.stopWaiting();
  await settle();
  const stallCancelled = stall.native.calls
    .filter((c) => c.name === "live.cancel")
    .map((c) => c.args[0]);
  for (const id of stallIds) assert.ok(stallCancelled.includes(id));
  assert.deepEqual(stall.app.dictations.kept.map((k) => k.code), ["stopped"]);
  stall.app.dictations.discard(stall.app.dictations.kept[0].dictation);
  assert.deepEqual(stall.app.dictations.kept, []);
});

test("timings.tidied is true only when clean-up returns usable text that was used", async () => {
  const w = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: false, tidy: true },
  });
  // Clean-up fails -> step ran, but tidied must be false.
  w.native.fail("tidy", "cleanup_timeout");
  w.native.realtimeSaid = "Book April, no wait, May.";
  await w.talk();
  assert.equal(w.native.count("tidy"), 1);
  assert.ok(w.app.dictations.last.get("tidying") !== null);
  assert.equal(w.app.dictations.last.tidied, false);
  assert.deepEqual(w.native.pasted, ["Book April, no wait, May."]);

  // Clean-up returns unusable control chars -> tidied must stay false.
  w.native.reply("tidy", "bad\u0007text");
  w.native.realtimeSaid = "Book April, no wait, May.";
  await w.talk();
  assert.equal(w.app.dictations.last.tidied, false);

  // Clean-up returns usable text -> tidied is true.
  w.native.reply("tidy", "Book May.");
  w.native.realtimeSaid = "Book April, no wait, May.";
  await w.talk();
  assert.equal(w.app.dictations.last.tidied, true);
  assert.deepEqual(w.native.pasted.at(-1), "Book May.");
});

test("recent timings track only the newest five pasted dictations", async () => {
  const w = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: false, tidy: true },
  });
  for (let i = 1; i <= 7; i++) {
    w.native.realtimeSaid = `Sentence ${i}.`;
    await w.talk();
  }
  assert.equal(w.app.dictations.recent.length, 5);
  assert.ok(w.app.dictations.recent.every((t) => t.engine === "realtime-mini" && t.fallback === false));
});

test("realtime quiet timeout under check=never is short when live words are on, long only when it is the only way", async () => {
  // With showWords on and check=never, realtime times out after QUIET_MS (2.5 s)
  // and falls back to live words, which still gets QUIET_ONLY_WAY_MS (8 s).
  const withLive = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: true,
      check: "never",
      tidy: true,
    },
  });
  let liveId;
  withLive.native.reply("live.finish", (id) => {
    if (withLive.native.streamEngines.get(id) === "live") liveId = id;
  });
  await withLive.talk();
  await withLive.clock.advance(2600);
  // Realtime timed out at 2.5 s, while live is still waiting up to 8 s.
  assert.deepEqual(withLive.native.pasted, []);
  assert.equal(withLive.app.dictations.kept.length, 0);
  await withLive.clock.advance(3000); // 5.6 s total: live still hasn't timed out.
  assert.equal(withLive.app.dictations.kept.length, 0);
  withLive.native.finishWords(liveId, "Live rescued it.");
  await settle();
  assert.deepEqual(withLive.native.pasted, ["Live rescued it."]);
  assert.equal(withLive.app.dictations.last.engine, "realtime-mini");
  assert.equal(withLive.app.dictations.last.fallback, true);

  // Without live words and check=never, realtime is the only way and gets 8 s.
  const onlyWay = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: false,
      check: "never",
      tidy: true,
    },
  });
  let rtId;
  onlyWay.native.reply("live.finish", (id) => {
    rtId = id;
  });
  await onlyWay.talk();
  await onlyWay.clock.advance(3000);
  assert.equal(onlyWay.app.dictations.kept.length, 0, "still waiting past 2.5 s");
  onlyWay.native.finishWords(rtId, "Arrived after three seconds.");
  await settle();
  assert.deepEqual(onlyWay.native.pasted, ["Arrived after three seconds."]);
  assert.equal(onlyWay.app.dictations.last.engine, "realtime-mini");
  assert.equal(onlyWay.app.dictations.last.fallback, false);

  // Still times out at 8 s if realtime stays silent with no live stream.
  const silentOnlyWay = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: false,
      check: "never",
      tidy: true,
    },
  });
  silentOnlyWay.native.reply("live.finish", () => {});
  await silentOnlyWay.talk();
  await silentOnlyWay.clock.advance(7900);
  assert.equal(silentOnlyWay.app.dictations.kept.length, 0);
  await silentOnlyWay.clock.advance(200);
  assert.deepEqual(
    silentOnlyWay.app.dictations.kept.map((k) => k.code),
    ["live_timeout"],
  );
  assert.equal(silentOnlyWay.native.count("transcribe"), 0);
});

test("Esc or discard while target lookup is pending never pastes or types afterwards", async () => {
  // 1. Esc while initial capture_dictation_target (places.get) is pending.
  const w1 = await open();
  const initialPlace = w1.native.hold("rememberPlace");
  await w1.talk("Should not paste.");
  assert.equal(w1.native.count("paste"), 0);
  await w1.press("Escape");
  initialPlace.answer();
  await settle();
  assert.deepEqual(w1.native.pasted, []);
  assert.equal(w1.native.count("paste"), 0);

  // 2. Esc while retry rememberPlace inside place() is pending.
  const w2 = await open();
  let calls = 0;
  let retryPlace;
  w2.native.reply("rememberPlace", () => {
    calls += 1;
    if (calls === 1) throw "insertion_nowhere_to_paste";
    const pending = Promise.withResolvers();
    retryPlace = pending;
    return pending.promise;
  });
  await w2.talk("Still should not paste.");
  assert.equal(calls, 2);
  await w2.press("Escape");
  retryPlace.resolve();
  await settle();
  assert.deepEqual(w2.native.pasted, []);
  assert.equal(w2.native.count("paste"), 0);

  // 3. Discard while target lookup is pending (including self-focused typeHere).
  const w3 = await open();
  w3.browser.front = true;
  w3.browser.box = true;
  const selfPlace = w3.native.hold("rememberPlace");
  await w3.talk("Discarded words.");
  const [active] = w3.app.dictations.active;
  assert.ok(active);
  w3.app.dictations.discard(active);
  selfPlace.fail("insertion_self_focused");
  await settle();
  assert.deepEqual(w3.browser.typed, []);
  assert.deepEqual(w3.native.pasted, []);

  // 4. pasteAgain stops quietly if its entry was evicted while rememberPlace was pending.
  const w4 = await open();
  w4.native.fail("rememberPlace", "insertion_nowhere_to_paste");
  await w4.talk("Old unpasted words.");
  const pendingAgain = w4.native.hold("rememberPlace");
  await w4.tap();
  // Evict the old entry with 10 short recordings (~400 ms each = 4 s < 5 s lookup timeout)
  // so rememberPlace in pasteAgain is still pending when the entry is evicted.
  w4.native.reply("rememberPlace", () => {});
  for (let i = 0; i < 10; i++) await w4.talk(`Newer ${i}.`, { seconds: 0.4 });
  assert.equal(
    w4.app.dictations.pastingAgain,
    true,
    "rememberPlace in pasteAgain is still pending when entry is evicted",
  );
  const pastedBefore = w4.native.pasted.length;
  pendingAgain.answer();
  await settle();
  assert.equal(w4.native.pasted.length, pastedBefore);
  assert.equal(w4.app.dictations.pastingAgain, false);
});

test("realtime reply requires live-words speech confirmation when live words are on", async () => {
  // 1. Live words already hold a word: accepted at once without awaiting live.finish.
  const immediate = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime-mini", showWords: true, tidy: true },
  });
  let liveFinishCount = 0;
  immediate.native.reply("live.finish", (id) => {
    if (immediate.native.streamEngines.get(id) === "live") {
      liveFinishCount += 1;
      return; // Never resolves — must not be awaited.
    }
    immediate.native.finishWords(id, "Confirmed right away.");
  });
  await immediate.press();
  await immediate.speak();
  await immediate.hears("Confirmed");
  await immediate.release();
  assert.equal(liveFinishCount, 1);
  assert.deepEqual(immediate.native.pasted, ["Confirmed right away."]);
  assert.equal(immediate.app.dictations.last.fallback, false);
  assert.equal(immediate.app.dictations.last.get("live"), null);

  // 2. No live words yet: waits for live.finish, and uses the realtime reply when words arrive late.
  const lateWords = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime", showWords: true, tidy: true },
  });
  let lateLiveId;
  lateWords.native.reply("live.finish", (id) => {
    if (lateWords.native.streamEngines.get(id) === "live") {
      lateLiveId = id;
      return;
    }
    lateWords.native.finishWords(id, "Clean realtime reply.");
  });
  await lateWords.talk();
  assert.deepEqual(lateWords.native.pasted, [], "waits for live stream to confirm speech");
  lateWords.native.finishWords(lateLiveId, "um clean realtime reply");
  await settle();
  assert.deepEqual(lateWords.native.pasted, ["Clean realtime reply."]);
  assert.equal(lateWords.native.count("tidy"), 0);
  assert.equal(lateWords.app.dictations.last.engine, "realtime");
  assert.equal(lateWords.app.dictations.last.fallback, false);

  // 3. Live text finishes empty: realtime reply is thrown away; goes on like empty live text.
  // 3a. Under check=never: returns nothing, no upload, not counted as fallback.
  const emptyNever = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime",
      showWords: true,
      check: "never",
      tidy: true,
    },
  });
  emptyNever.native.said = "";
  emptyNever.native.realtimeSaid = "Hallucinated words from desk clicks.";
  await emptyNever.talk();
  assert.deepEqual(emptyNever.native.pasted, []);
  assert.equal(emptyNever.native.count("transcribe"), 0);
  assert.equal(emptyNever.app.dictations.last, null);

  // 3b. Under check=needed when WAV also returns empty: returns nothing, not counted as fallback.
  const emptyNeeded = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: true,
      check: "needed",
      tidy: true,
    },
  });
  emptyNeeded.native.said = "";
  emptyNeeded.native.recorded = "";
  emptyNeeded.native.realtimeSaid = "Made up word.";
  await emptyNeeded.talk();
  assert.deepEqual(emptyNeeded.native.pasted, []);
  assert.equal(emptyNeeded.native.count("transcribe"), 1);
  assert.equal(emptyNeeded.app.dictations.last, null);

  // 3c. Under check=needed when WAV upload produces text: uses upload and counts as fallback.
  const emptyUploaded = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: true,
      check: "needed",
      tidy: true,
    },
  });
  emptyUploaded.native.said = "";
  emptyUploaded.native.recorded = "Actual spoken words.";
  emptyUploaded.native.realtimeSaid = "Unconfirmed realtime words.";
  await emptyUploaded.talk();
  assert.deepEqual(emptyUploaded.native.pasted, ["Actual spoken words."]);
  assert.equal(emptyUploaded.native.count("transcribe"), 1);
  assert.equal(emptyUploaded.app.dictations.last.engine, "realtime-mini");
  assert.equal(emptyUploaded.app.dictations.last.fallback, true);

  // 4. Live stream fails while confirming: discard realtime reply and follow failed-live fallback.
  const liveFailed = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: true,
      check: "needed",
      tidy: true,
    },
  });
  liveFailed.native.recorded = "Recovered from upload.";
  liveFailed.native.reply("live.finish", (id) => {
    if (liveFailed.native.streamEngines.get(id) === "live") {
      liveFailed.native.streams.get(id)?.({
        streamId: id,
        kind: "error",
        code: "live_disconnected",
      });
      return;
    }
    liveFailed.native.finishWords(id, "Unconfirmed reply.");
  });
  await liveFailed.talk();
  assert.deepEqual(liveFailed.native.pasted, ["Recovered from upload."]);
  assert.equal(liveFailed.native.count("transcribe"), 1);
  assert.equal(liveFailed.app.dictations.last.engine, "realtime-mini");
  assert.equal(liveFailed.app.dictations.last.fallback, true);

  // 4b. Under check=never, failed live stream keeps recording and never pastes unconfirmed reply.
  const liveFailedNever = await open({
    dev: true,
    preferences: {
      welcomed: true,
      engine: "realtime-mini",
      showWords: true,
      check: "never",
      tidy: true,
    },
  });
  liveFailedNever.native.reply("live.finish", (id) => {
    if (liveFailedNever.native.streamEngines.get(id) === "live") {
      liveFailedNever.native.streams.get(id)?.({
        streamId: id,
        kind: "error",
        code: "live_disconnected",
      });
      return;
    }
    liveFailedNever.native.finishWords(id, "Unconfirmed reply.");
  });
  await liveFailedNever.talk();
  assert.deepEqual(liveFailedNever.native.pasted, []);
  assert.equal(liveFailedNever.native.count("transcribe"), 0);
  assert.deepEqual(
    liveFailedNever.app.dictations.kept.map((k) => k.code),
    ["live_disconnected"],
  );

  // 5. Esc, discard, and Stop waiting all work while awaiting live speech confirmation.
  const makeWaiting = async (check = "needed") => {
    const w = await open({
      dev: true,
      preferences: {
        welcomed: true,
        engine: "realtime-mini",
        showWords: true,
        check,
        tidy: true,
      },
    });
    let liveId;
    w.native.reply("live.finish", (id) => {
      if (w.native.streamEngines.get(id) === "live") {
        liveId = id;
        return;
      }
      w.native.finishWords(id, "Waiting for confirmation.");
    });
    await w.talk();
    assert.deepEqual(w.native.pasted, []);
    return { w, liveId };
  };

  // 5a. Esc cancels live confirmation and drops the recording.
  const escWait = await makeWaiting();
  await escWait.w.press("Escape");
  escWait.w.native.finishWords(escWait.liveId, "Too late.");
  await settle();
  assert.deepEqual(escWait.w.native.pasted, []);
  assert.deepEqual(escWait.w.app.dictations.kept, []);
  assert.ok(
    escWait.w.native.calls.some(
      (c) => c.name === "live.cancel" && c.args[0] === escWait.liveId,
    ),
  );

  // 5b. Discard cancels live confirmation and drops the recording.
  const discardWait = await makeWaiting();
  discardWait.w.app.dictations.discard(discardWait.w.app.dictations.active[0]);
  discardWait.w.native.finishWords(discardWait.liveId, "Too late.");
  await settle();
  assert.deepEqual(discardWait.w.native.pasted, []);
  assert.deepEqual(discardWait.w.app.dictations.kept, []);

  // 5c. Stop waiting cancels live confirmation and keeps the recording.
  const stopWait = await makeWaiting("never");
  for (let elapsed = 0; elapsed < STALLED_MS; elapsed += 2000) {
    await stopWait.w.clock.advance(2000);
    stopWait.w.native.streams.get(stopWait.liveId)?.({
      streamId: stopWait.liveId,
      kind: "delta",
      itemId: "a",
      text: ".",
    });
  }
  await stopWait.w.clock.advance(100);
  assert.equal(stopWait.w.app.dictations.stalled, true);
  stopWait.w.app.dictations.stopWaiting();
  await settle();
  assert.deepEqual(stopWait.w.native.pasted, []);
  assert.deepEqual(
    stopWait.w.app.dictations.kept.map((k) => k.code),
    ["stopped"],
  );
  assert.ok(
    stopWait.w.native.calls.some(
      (c) => c.name === "live.cancel" && c.args[0] === stopWait.liveId,
    ),
  );

  // 6. Live words off: nothing to compare with, so the realtime reply is used at once.
  const liveOff = await open({
    dev: true,
    preferences: { welcomed: true, engine: "realtime", showWords: false, tidy: true },
  });
  liveOff.native.realtimeSaid = "Used directly without live words.";
  await liveOff.talk();
  assert.deepEqual(liveOff.native.pasted, ["Used directly without live words."]);
  assert.equal(liveOff.app.dictations.last.fallback, false);
});

test("each dictation passes its own session id for screen words and forgets them only when truly over", async () => {
  const w = await open({ preferences: { welcomed: true, check: "always" } });

  // 1. Normal completion: session id matches across readScreenWords, rememberPlace, transcribe, and forgetScreenWords.
  await w.talk("Finished cleanly.");
  const firstProfile = w.native.calls.find((c) => c.name === "readScreenWords");
  const firstId = firstProfile.args[0];
  assert.ok(typeof firstId === "string" && firstId.length > 0);
  assert.equal(
    w.native.calls.find((c) => c.name === "rememberPlace").args[0],
    firstId,
  );
  assert.equal(
    w.native.calls.find((c) => c.name === "transcribe").args[2],
    firstId,
  );
  assert.deepEqual(
    w.native.calls
      .filter((c) => c.name === "forgetScreenWords")
      .map((c) => c.args[0]),
    [firstId],
  );

  // 2. Failed upload kept for Try again: screen words stay until retry succeeds.
  w.native.calls.length = 0;
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const keptId = w.native.calls.find((c) => c.name === "readScreenWords").args[0];
  assert.notEqual(keptId, firstId);
  assert.equal(w.app.dictations.kept.length, 1);
  assert.equal(
    w.native.count("forgetScreenWords"),
    0,
    "kept recording must retain its screen words for Try again",
  );

  // Retrying passes the same session id and forgets screen words once retry succeeds.
  w.native.reply("transcribe", () => "Recovered.");
  await w.app.dictations.retry();
  await settle();
  const retryCall = w.native.calls
    .filter((c) => c.name === "transcribe")
    .at(-1);
  assert.equal(retryCall.args[2], keptId);
  assert.deepEqual(
    w.native.calls
      .filter((c) => c.name === "forgetScreenWords")
      .map((c) => c.args[0]),
    [keptId],
  );

  // 3. Discarded kept recording also forgets its screen words.
  w.native.calls.length = 0;
  w.native.fail("transcribe", "transcription_network_failed");
  await w.talk();
  const discardedId = w.native.calls.find((c) => c.name === "readScreenWords").args[0];
  assert.equal(w.native.count("forgetScreenWords"), 0);
  w.app.dictations.discard(w.app.dictations.kept[0].dictation);
  await settle();
  assert.deepEqual(
    w.native.calls
      .filter((c) => c.name === "forgetScreenWords")
      .map((c) => c.args[0]),
    [discardedId],
  );

  // 4. Overlapping dictations pass distinct session ids to live.start.
  const overlap = await open({ preferences: { welcomed: true, check: "needed" } });
  const slowFinish = overlap.native.hold("live.finish");
  await overlap.press();
  await overlap.speak(1);
  await overlap.release();
  await overlap.press();
  await overlap.speak(1);
  await overlap.release();
  const liveIds = overlap.native.calls
    .filter((c) => c.name === "live.start")
    .map((c) => c.args[4]);
  assert.equal(liveIds.length, 4);
  assert.equal(liveIds[0], liveIds[1]);
  assert.equal(liveIds[2], liveIds[3]);
  assert.notEqual(liveIds[0], liveIds[2]);
  slowFinish.answer();
  await settle();
});

test("recording, release and paste timings are unchanged when the screen read never answers", async () => {
  async function run({ hang }) {
    const w = await open({ preferences: { welcomed: true, check: "needed" } });
    if (hang) w.native.hold("readScreenWords");
    const pressedAt = w.clock.now();
    await w.press();
    const at = (name) => w.native.calls.find((c) => c.name === name).at;
    const delays = {
      mic: at("capture.start") - pressedAt,
      profile: at("appProfile") - pressedAt,
      target: at("rememberPlace") - pressedAt,
      live: at("live.start") - pressedAt,
    };
    await w.speak(1);
    const releasedAt = w.clock.now();
    await w.release();
    assert.equal(w.native.count("readScreenWords"), 1);
    return {
      ...delays,
      pasteAfterRelease: at("paste") - releasedAt,
      pasted: w.native.pasted,
    };
  }

  const normal = await run({ hang: false });
  const hung = await run({ hang: true });
  assert.deepEqual(hung, normal);
  assert.equal(hung.mic, 0);
  assert.equal(hung.pasteAfterRelease, 0);
  assert.deepEqual(hung.pasted, ["Let's meet at ten."]);
});

test("the screen is read once, and only after the microphone has started", async () => {
  const w = await open({ preferences: { welcomed: true, check: "needed" } });
  const microphone = w.native.hold("capture.start");
  await w.press();
  assert.equal(w.native.count("capture.start"), 1);
  assert.equal(w.native.count("readScreenWords"), 0);
  microphone.answer({ deviceName: "Built-in microphone" });
  await settle();
  const calls = w.native.calls.filter((c) => c.name === "readScreenWords");
  assert.equal(calls.length, 1);
  assert.equal(
    calls[0].args[0],
    w.native.calls.find((c) => c.name === "rememberPlace").args[0],
  );
});

test("a refused microphone means the screen is not read", async () => {
  const w = await open({ preferences: { welcomed: true, check: "needed" } });
  w.native.fail("capture.start", "microphone_permission_denied");
  await w.press();
  await w.release();
  assert.equal(w.native.count("capture.start"), 1);
  assert.equal(w.native.count("readScreenWords"), 0);
});
