import assert from "node:assert/strict";
import test from "node:test";
import * as platform from "#platform";
import { settingsPanels } from "../src/app.ts";
import { homeView } from "../src/homeView.ts";
import { defaultPreferences } from "../src/preferences.ts";
import { open, settle, speech } from "./fakes.mjs";

const names = (app) => app.steps.map((step) => step.name);
const next = (app) => app.steps.find((step) => !step.done)?.name;

test("the window appears once it knows what to say, or after a moment", async () => {
  let key;
  const w = await open({ prepare: (native) => (key = native.hold("hasKey")) });
  assert.equal(w.app.started, false);
  assert.equal(w.native.count("ready"), 0);
  key.answer(true);
  await settle();
  assert.equal(w.app.started, true);
  assert.equal(w.native.count("ready"), 1);

  const slow = await open({ prepare: (native) => void native.hold("hasKey") });
  await slow.clock.advance(1000);
  assert.equal(slow.native.count("ready"), 1);
});

test("a new user goes through the steps, and dictating completes the last one", async () => {
  const w = await open({
    preferences: null,
    key: "missing",
    system: { microphone: "ask", typing: "blocked" },
  });
  assert.equal(w.app.firstRun, true);
  assert.deepEqual(
    names(w.app),
    platform.asksToType
      ? ["key", "microphone", "typing", "try"]
      : ["key", "microphone", "try"],
  );
  assert.equal(next(w.app), "key");
  assert.equal(await w.app.saveKey("sk-disposable-key"), null);
  assert.equal(next(w.app), "microphone");
  w.native.system.microphone = "ready";
  await w.app.allow("microphone");
  if (platform.asksToType) {
    assert.equal(next(w.app), "typing");
    w.native.system.typing = "ready";
    await w.app.allow("typing");
  }
  assert.equal(next(w.app), "try");
  w.native.fail("rememberPlace", "insertion_nowhere_to_paste");
  await w.talk();
  assert.equal(next(w.app), "try", "words that landed nowhere don't count");
  assert.notEqual(w.stored?.welcomed, true);
  w.native.reply("rememberPlace", null);
  await w.tap();
  assert.equal(next(w.app), undefined);
  assert.equal(w.stored.welcomed, true, "closing the window now is fine too");
  assert.equal(w.app.firstRun, true, "but the steps stay until the user moves on");
  w.app.finishFirstRun();
  assert.equal(w.app.firstRun, false);
});

test("in YapYap's own window words need a text box, or the list on screen", async () => {
  const w = await open();
  w.native.fail("rememberPlace", "insertion_self_focused");
  w.browser.front = true;
  await w.talk();
  assert.equal(w.overlay.phase, "done");
  w.app.go("general");
  await w.talk();
  assert.equal(w.overlay.text, "Nowhere to paste that.");
  w.browser.box = true;
  await w.tap();
  assert.equal(w.overlay.phase, "done");
  assert.equal(w.browser.typed.length, 1);
});

test("someone who already used YapYap doesn't see the first-run steps", async () => {
  const w = await open({ preferences: { shortcut: "Ctrl+Alt+D", cleanup: true } });
  assert.equal(w.app.firstRun, false);
  assert.equal(w.stored.welcomed, true);
  assert.deepEqual([...w.native.shortcuts.keys()], ["Ctrl+Alt+D"]);

  const without = await open({ preferences: { cleanup: true }, key: "missing" });
  assert.equal(without.app.firstRun, true, "without a key there is something left to do");
});

test("an update doesn't change the keys of someone who never opened Settings", async () => {
  const w = await open({ preferences: null, earlier: true });
  assert.equal(w.app.firstRun, false);
  assert.deepEqual([...w.native.shortcuts.keys()], ["Ctrl+Alt+F8"]);
  assert.equal(w.stored.shortcut, "Ctrl+Alt+F8");
});

test("changes made elsewhere are noticed when the window comes back", async () => {
  const w = await open({ key: "locked", system: { microphone: "blocked" } });
  assert.equal(w.app.key, "locked");
  w.native.key = "saved";
  w.native.system.microphone = "ready";
  w.app.returned();
  await settle();
  assert.equal(w.app.key, "saved");
  assert.equal(w.app.system.microphone, "ready");
});

test("while a permission is being changed, YapYap keeps looking", async () => {
  const w = await open({ system: { typing: "blocked" } });
  const looks = () => w.native.count("systemStatus");
  const stop = w.app.watchSystem();
  w.native.system.typing = "ready";
  await w.clock.advance(1100);
  assert.equal(w.app.system.typing, "ready");
  // Not while nobody can see the answer.
  w.browser.hidden = true;
  let before = looks();
  await w.clock.advance(5000);
  assert.equal(looks(), before);
  w.browser.hidden = false;
  await w.clock.advance(1100);
  assert.ok(looks() > before);
  stop();
  before = looks();
  await w.clock.advance(5000);
  assert.equal(looks(), before);
});

test("what to allow on the Mac follows its version, and can cover some apps only", async () => {
  const sub = (w) => homeView(w.app).sub;
  const typing = "blocked";
  const before = await open({ system: { typing, typingSetting: "accessibility" } });
  assert.match(sub(before), /^Add YapYap to the list that opens,/);
  const w = await open({ system: { typing, typingSetting: "override" } });
  assert.match(sub(w), /^Click \+, add YapYap,/);

  // The user chose a few apps, and talks in another one.
  w.native.system.typing = "ready";
  w.app.returned();
  await settle();
  assert.equal(homeView(w.app).say, null);
  w.native.fail("rememberPlace", "insertion_accessibility_denied");
  await w.talk();
  assert.equal(w.overlay.hint, "Open YapYap to allow it.");
  assert.equal(homeView(w.app).say, "YapYap can't type in that app.");
  assert.deepEqual(homeView(w.app).actions, ["typing"]);
  assert.equal(w.app.dictations.entries.length, 1, "the words are in the list");
  await w.app.allow("typing");
  assert.equal(homeView(w.app).say, null, "System Settings is in front now");

  await w.talk();
  assert.equal(homeView(w.app).say, "YapYap can't type in that app.");
  w.native.reply("rememberPlace", null);
  await w.talk();
  assert.equal(homeView(w.app).say, null, "the next app was fine");
});

test("a key OpenAI turns down isn't saved, and one that can't be checked is", async () => {
  const w = await open({ key: "missing" });
  w.native.fail("saveKey", "validation_unauthorized");
  assert.equal(await w.app.saveKey("sk-disposable-key"), "validation_unauthorized");
  assert.equal(w.app.key, "missing");
  assert.equal(w.app.checkingKey, false);
  w.native.reply("saveKey", "unchecked");
  assert.equal(await w.app.saveKey("sk-disposable-key"), null);
  assert.equal(w.app.key, "saved", "saved, but not known to work");
});

test("Settings finds out whether the saved key works", async () => {
  const w = await open();
  w.app.go("general");
  await settle();
  assert.equal(w.app.key, "working");
  w.app.go("general");
  await settle();
  assert.equal(w.native.count("checkKey"), 1, "once is enough");

  const rejected = await open();
  rejected.native.fail("checkKey", "validation_unauthorized");
  rejected.app.go("general");
  await settle();
  assert.equal(rejected.app.key, "rejected");

  const offline = await open();
  offline.native.fail("checkKey", "validation_network_failed");
  offline.app.go("general");
  await settle();
  assert.equal(offline.app.key, "saved", "being offline says nothing about the key");
});

test("a key that can't be removed stays", async () => {
  const w = await open();
  w.native.fail("removeKey", "credential_access_denied");
  assert.equal(await w.app.removeKey(), false);
  assert.equal(w.app.key, "saved");
  w.native.reply("removeKey", null);
  assert.equal(await w.app.removeKey(), true);
  assert.equal(w.app.key, "missing");
});

test("unlocking the key finishes what was waiting for it", async () => {
  const w = await open();
  w.native.fail("live.finish", "credential_access_denied");
  await w.talk();
  assert.equal(w.app.key, "locked");
  assert.equal(w.app.dictations.kept.length, 1);
  await w.app.unlockKey();
  await settle();
  assert.equal(w.app.dictations.kept.length, 0);
});

test("a connection is kept ready only while it's of use", async () => {
  const asked = (w) =>
    w.native.calls
      .filter((call) => call.name === "live.prewarm")
      .map((call) => call.args[0]);
  const w = await open();
  assert.deepEqual(asked(w), [["live", "realtime-mini"]]);
  await w.app.removeKey();
  assert.deepEqual(asked(w), [["live", "realtime-mini"], []]);
  const full = await open({
    preferences: { welcomed: true, check: "always", showWords: false },
  });
  assert.deepEqual(asked(full), [[]]);
  full.app.setPreferences({ showWords: true });
  assert.deepEqual(asked(full), [[], ["live"]]);
});

test("switching the Dev speech model prewarms only the needed kinds and is ignored outside dev builds", async () => {
  assert.deepEqual(settingsPanels(false), ["general", "dictation", "vocabulary", "advanced"]);
  assert.deepEqual(settingsPanels(true), ["general", "dictation", "vocabulary", "advanced", "dev"]);

  const asked = (w) =>
    w.native.calls
      .filter((call) => call.name === "live.prewarm")
      .map((call) => call.args[0]);

  const dev = await open({ dev: true });
  assert.equal(dev.app.preferences.engine, "realtime-mini");
  assert.deepEqual(asked(dev), [["live", "realtime-mini"]]);
  dev.app.setPreferences({ engine: "realtime" });
  assert.deepEqual(asked(dev).at(-1), ["live", "realtime"]);
  dev.app.setPreferences({ showWords: false });
  assert.deepEqual(asked(dev).at(-1), ["realtime"]);
  dev.app.setPreferences({ tidy: false });
  assert.deepEqual(asked(dev).at(-1), ["live"]);
  dev.app.setPreferences({ tidy: true });
  assert.deepEqual(asked(dev).at(-1), ["realtime"]);
  dev.app.setPreferences({ check: "always" });
  assert.deepEqual(asked(dev).at(-1), []);
  dev.app.setPreferences({ showWords: true });
  assert.deepEqual(asked(dev).at(-1), ["live"]);
  dev.app.setPreferences({ check: "needed" });
  assert.deepEqual(asked(dev).at(-1), ["live", "realtime"]);
  dev.app.setPreferences({ engine: "live" });
  assert.deepEqual(asked(dev).at(-1), ["live"]);
  await dev.app.removeKey();
  assert.deepEqual(asked(dev).at(-1), []);

  // Released builds always use realtime-mini, regardless of stored engine or setPreferences.
  for (const storedEngine of ["live", "today", "realtime", "bogus"]) {
    const prod = await open({
      dev: false,
      preferences: { welcomed: true, engine: storedEngine },
    });
    assert.equal(prod.app.preferences.engine, "realtime-mini");
    assert.deepEqual(asked(prod), [["live", "realtime-mini"]]);
    prod.app.setPreferences({ engine: "realtime" });
    assert.equal(prod.app.preferences.engine, "realtime-mini");
    prod.app.setPreferences({ engine: "live" });
    assert.equal(prod.app.preferences.engine, "realtime-mini");
    prod.app.setPreferences({ check: "always", showWords: false });
    assert.deepEqual(asked(prod).at(-1), []);
    prod.app.setPreferences({ showWords: true });
    assert.deepEqual(asked(prod).at(-1), ["live"]);
    prod.app.setPreferences({ check: "needed", tidy: false });
    assert.deepEqual(asked(prod).at(-1), ["live"]);
    prod.app.go("dev");
    assert.equal(prod.app.screen, "home");
  }
});

test("a shortcut another app has is reported, and the old one keeps working", async () => {
  const w = await open();
  w.native.shortcuts.set("Ctrl+Alt+J", () => {});
  assert.equal(await w.app.changeShortcut("Ctrl+Alt+J"), false);
  assert.equal(w.app.shortcut, "ready");
  assert.equal(w.app.preferences.shortcut, defaultPreferences.shortcut);
  assert.equal(await w.app.changeShortcut("Ctrl+Alt+K"), true);
  assert.equal(w.stored.shortcut, "Ctrl+Alt+K");
  assert.deepEqual([...w.native.shortcuts.keys()].sort(), ["Ctrl+Alt+J", "Ctrl+Alt+K"]);
  await w.press("Ctrl+Alt+K");
  await w.speak();
  await w.release("Ctrl+Alt+K");
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);

  const taken = await open({
    prepare: (native) => native.shortcuts.set(defaultPreferences.shortcut, () => {}),
  });
  assert.equal(taken.app.shortcut, "taken");
  assert.equal(homeView(taken.app).say, "Another app uses your shortcut.");
});

test("while choosing a shortcut the old one is off, and comes back afterwards", async () => {
  const w = await open();
  await w.app.pauseShortcut();
  assert.equal(w.native.shortcuts.size, 0);
  assert.equal(w.app.shortcut, "paused");
  await w.app.keepShortcut();
  assert.deepEqual([...w.native.shortcuts.keys()], [defaultPreferences.shortcut]);
  assert.equal(w.app.shortcut, "ready");
});

test("the microphone test hears a voice, or says that it doesn't", async () => {
  const w = await open();
  w.app.go("general");
  w.app.testMicrophone();
  await settle();
  assert.equal(w.app.microphoneTest.state, "listening");
  await w.speak(0.3, speech);
  assert.equal(w.app.microphoneTest.state, "heard");
  await w.clock.advance(1700);
  assert.equal(w.app.microphoneTest, null);
  assert.equal(w.native.microphone, null, "the microphone is off again");

  w.app.testMicrophone();
  await w.clock.advance(6100);
  assert.equal(w.app.microphoneTest.state, "silent");
  assert.equal(w.native.microphone, null);
  await w.clock.advance(4100);
  assert.equal(w.app.microphoneTest, null);

  w.native.fail("capture.start", "microphone_unavailable");
  w.app.testMicrophone();
  await settle();
  assert.deepEqual(w.app.microphoneTest, { state: "failed", problem: "No microphone found." });
  assert.equal(w.native.count("live.start"), 0, "nothing was sent anywhere");
});

test("a dictation takes the microphone over from its test, and so does leaving", async () => {
  const w = await open();
  w.app.go("general");
  w.app.testMicrophone();
  await settle();
  await w.press();
  assert.equal(w.app.microphoneTest, null);
  assert.equal(w.overlay.phase, "listening");
  await w.speak();
  await w.release();
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);

  w.app.testMicrophone();
  await settle();
  w.app.go("home");
  await settle();
  assert.equal(w.native.microphone, null);
});

test("the paste test counts down, pastes once and says how it went", async () => {
  const w = await open();
  w.app.go("advanced");
  void w.app.testPaste();
  await settle();
  assert.deepEqual(w.app.pasteTest, { countdown: 5 });
  void w.app.testPaste();
  await w.clock.advance(4100);
  assert.deepEqual(w.app.pasteTest, { countdown: 1 });
  assert.deepEqual(w.native.pasted, []);
  await w.clock.advance(1000);
  assert.deepEqual(w.native.pasted, [platform.insertionTestText]);
  assert.match(w.app.pasteTest.result, /^It works\./);

  w.native.fail("rememberPlace", "insertion_nowhere_to_paste");
  void w.app.testPaste();
  await w.clock.advance(5100);
  assert.deepEqual(w.app.pasteTest, { result: "Nowhere to paste that." });

  void w.app.testPaste();
  await settle();
  w.app.go("home");
  await w.clock.advance(6000);
  assert.equal(w.native.pasted.length, 1, "leaving calls it off");
});

test("a word that was learned shows in the overlay", async () => {
  const w = await open();
  w.native.emit("personalization-learned", [
    { heard: "Preeya", meant: "Priya", rule: false },
  ]);
  await settle();
  assert.deepEqual(w.overlay.learned, { heard: "Preeya", meant: "Priya" });
  await w.clock.advance(4100);
  assert.equal(w.overlay.phase, "hidden");
});

test("Settings can be opened from the menu", async () => {
  const w = await open();
  w.native.emit("open-settings");
  await settle();
  assert.equal(w.app.screen, "general");
});

test("settings that can't be stored still work, and the user is told", async () => {
  const w = await open();
  w.browser.storage.setItem = () => {
    throw new Error("full");
  };
  w.app.setPreferences({ tidy: false });
  assert.equal(w.app.preferences.tidy, false);
  assert.equal(w.app.unsaved, true);
});

test("a microphone chosen before 0.3 is found again by its name", async () => {
  const w = await open({
    preferences: { microphone: "browser-id-1" },
    prepare(_native, browser) {
      browser.microphoneName = async (id) =>
        id === "browser-id-1" ? "Desk microphone" : null;
    },
  });
  assert.equal(w.app.preferences.microphone, "Desk microphone");
  assert.equal(w.stored.microphoneName, "Desk microphone");
  await w.press();
  assert.equal(w.native.microphone.name, "Desk microphone");
});

test("an unplugged microphone is replaced by the system's default", async () => {
  const w = await open({
    preferences: { welcomed: true, microphoneName: "Headset" },
  });
  w.native.reply("capture.start", (name, receive) => {
    if (name) throw "microphone_device_missing";
    w.native.microphone = { receive, frames: 0, name };
    return { deviceName: "Built-in microphone" };
  });
  await w.talk();
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.equal(w.app.preferences.microphone, "Headset", "it's used again once it's back");
});

test("an overlay that fails never stops dictation", async () => {
  const w = await open();
  w.native.fail("updateOverlay", "overlay_unavailable");
  await w.talk();
  assert.deepEqual(w.native.pasted, ["Let's meet at ten."]);
  assert.ok(w.app.events.some((event) => /overlay/.test(event.text)));
});

test("looking for updates says what it found", async () => {
  const w = await open();
  const checking = w.app.checkForUpdates();
  assert.equal(w.app.updateCheck.state, "checking");
  await checking;
  assert.equal(w.app.updateCheck.state, "latest");
  w.native.fail("checkForUpdates", "offline");
  await w.app.checkForUpdates();
  assert.equal(w.app.updateCheck.state, "failed");
  w.native.emit("update-status", { state: "ready", version: "0.4.0" });
  assert.equal(w.app.update.version, "0.4.0");
});

test("the headline is about the most important thing", async () => {
  const say = (w) => homeView(w.app).say;
  const ready = await open();
  assert.equal(say(ready), null, "the usual sentence");
  assert.equal(say(await open({ key: "missing" })), "YapYap needs your OpenAI key.");
  assert.equal(say(await open({ system: { microphone: "blocked" } })), "YapYap can't hear you.");
  assert.equal(say(await open({ system: { typing: "blocked" } })), "YapYap can't type in other apps.");

  ready.native.fail("live.finish", "live_unauthorized");
  await ready.talk();
  const view = homeView(ready.app);
  assert.equal(view.say, "OpenAI didn't accept your key.");
  assert.equal(view.sub, "Your recording is safe. Add a working key and YapYap will finish it.");
  assert.deepEqual(view.actions, ["key"]);
});
