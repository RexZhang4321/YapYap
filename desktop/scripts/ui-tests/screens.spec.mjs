// Every screen in every state: it fits at any window size, nothing covers
// anything else, everything can be read in light and dark, and every control
// has a name.
import { expect, fail, look, open, say, talk, test } from "./help.mjs";

const long =
  "Thursday at three works for me, and I would like to finish the onboarding screens first so that we have something real to show. ".repeat(
    5,
  );

const settings = async (page, panel) => {
  await page.getByRole("button", { name: "Settings" }).click();
  if (panel)
    await page.getByRole("button", { name: panel, exact: true }).click();
};

const screens = {
  "nothing said yet": {},
  "some words": {
    async act(page) {
      await say(page, "It went out Monday, no wait, Tuesday.", {
        tidied: "It went out on Tuesday.",
      });
      await say(page, long);
      await page.evaluate(() =>
        fake.refuse("insert_dictation_text", "insertion_nowhere_to_paste"),
      );
      await say(page, "Moving the launch gives us one more week.");
      await say(page, "One more.");
    },
  },
  listening: { act: (page) => talk(page) },
  "no key": { query: "?key=missing" },
  "a locked key": { query: "?key=locked" },
  "an unreadable key": { query: "?key=unreadable" },
  "microphone not asked for yet": { query: "?microphone=ask" },
  "microphone turned off": { query: "?microphone=blocked" },
  "typing not allowed": { query: "?typing=blocked" },
  "typing not allowed, macOS 27.3": {
    query: "?typing=blocked&setting=override",
  },
  "the shortcut is taken": {
    act: (page) => page.evaluate(() => fake.taken.push(...fake.shortcuts)),
    async then(page) {
      await settings(page);
      await page.getByRole("button", { name: "Change" }).click();
      await page.keyboard.press("Escape");
      await page.getByRole("button", { name: "Back" }).click();
    },
  },
  "a kept recording, OpenAI turned the key down": {
    act: (page) => fail(page, "transcription_unauthorized"),
  },
  "a kept recording, replacing the key": {
    async act(page) {
      await fail(page, "transcription_unauthorized");
      await page.getByRole("button", { name: "Replace key" }).click();
    },
  },
  "a long kept recording, offline": {
    act: (page) => fail(page, "validation_network_failed", 83),
  },
  "two kept recordings, out of credit": {
    async act(page) {
      await fail(page, "transcription_rate_limited");
      await fail(page, "transcription_rate_limited");
    },
  },
  "an update is ready": {
    act: (page) =>
      page.evaluate(() =>
        fake.emit("update-status", { state: "ready", version: "0.4.0" }),
      ),
  },
  "an update is downloading": {
    act: (page) =>
      page.evaluate(() =>
        fake.emit("update-status", {
          state: "downloading",
          version: "0.4.0",
          progress: 40,
        }),
      ),
  },
  "first run: key": { query: "?new&key=missing&microphone=ask&typing=blocked" },
  "first run: a wrong key": {
    query: "?new&key=missing&microphone=ask&typing=blocked",
    async act(page) {
      await page.evaluate(() =>
        fake.refuse("save_api_key", "validation_unauthorized"),
      );
      await page.getByLabel("OpenAI key").fill("sk-disposable-example");
      await page.keyboard.press("Enter");
      await page.getByText("OpenAI didn't accept that key.").waitFor();
    },
  },
  "first run: microphone": { query: "?new&microphone=ask&typing=blocked" },
  "first run: microphone turned off": {
    query: "?new&microphone=blocked&typing=blocked",
  },
  "first run: typing": { query: "?new&typing=blocked" },
  "first run: typing, macOS 27.3": {
    query: "?new&typing=blocked&setting=override",
  },
  "first run: trying it": { query: "?new" },
  "first run: done": {
    query: "?new",
    async act(page) {
      await page.evaluate(() =>
        fake.refuse("capture_dictation_target", "insertion_self_focused"),
      );
      await say(page, "Hello there, this is YapYap.");
    },
  },
  "settings: general": { act: (page) => settings(page) },
  "settings: a key that doesn't work": {
    async act(page) {
      await page.evaluate(() =>
        fake.refuse("validate_api_key", "validation_unauthorized"),
      );
      await settings(page);
      await page.getByRole("button", { name: "Replace" }).click();
    },
  },
  "settings: locked key": {
    query: "?key=locked",
    act: (page) => settings(page),
  },
  "settings: testing the microphone": {
    async act(page) {
      await settings(page);
      await page.getByRole("button", { name: "Test" }).click();
      await page.waitForFunction(() => fake.count("start_native_capture") > 0);
      await page.evaluate(() => fake.hear(0.008, 0.009));
    },
  },
  "settings: a microphone with a long name": {
    async act(page) {
      await page.evaluate(() =>
        fake.names.push(
          "Microphone Array (Intel® Smart Sound Technology for Digital Microphones)",
        ),
      );
      await settings(page);
      await page.getByLabel("Microphone").selectOption({ index: 3 });
    },
  },
  "settings: choosing a shortcut": {
    async act(page) {
      await settings(page);
      await page.getByRole("button", { name: "Change" }).click();
      await page.keyboard.down("Control");
      await page.keyboard.down("Shift");
    },
  },
  "settings: dictation": {
    async act(page) {
      await settings(page, "Dictation");
      await page.getByRole("button", { name: /What YapYap sends/ }).click();
    },
  },
  "settings: vocabulary": {
    async act(page) {
      await page.evaluate(() => {
        const words = [
          "Rust",
          "Zhāng Wěi",
          "Kubernetes",
          "HAN-49",
          "Donaudampfschifffahrtsgesellschaftskapitän",
        ];
        fake.vocabulary.terms = words
          .map((text) => ({ text, learned: false, uses: 0 }))
          .concat({ text: "Playwright", learned: true, uses: 2 });
        fake.vocabulary.corrections = [
          { heard: "play right", meant: "Playwright", count: 3 },
          { heard: "cube control", meant: "kubectl", count: 1 },
        ];
      });
      await settings(page, "Vocabulary");
      await page.getByLabel("Add a name or word").fill("x".repeat(200));
      await page.keyboard.press("Enter");
    },
  },
  "settings: advanced": {
    async act(page) {
      await say(page, "um hello", { tidied: "Hello." });
      await settings(page, "Advanced");
      await page.getByRole("button", { name: "Details" }).click();
      await page.getByRole("button", { name: "Open" }).click();
    },
  },
};

test("the look at a screen notices what is wrong with it", async ({ page }) => {
  await open(page);
  await page.evaluate(() => {
    const [microphone, settings] = document.querySelectorAll("footer button");
    settings.replaceChildren();
    microphone.style.width = "90px";
    microphone.querySelector(".name").style.textOverflow = "clip";
    document.querySelector(".sub").style.color = "#bbb";
    const other = document.createElement("button");
    other.textContent = "Another button";
    other.style = "position: fixed; left: 380px; top: 60px; font-family: serif";
    document.querySelector("main").append(other);
    const combo = document.querySelector(".combo");
    combo.after(combo.cloneNode(true));
    combo.style = "position: absolute";
  });
  const found = (await look(page)).join("\n");
  for (const problem of [
    /names: <button/,
    /light: "Let go.*" has a contrast of 1/,
    /"System default" is cut off/,
    /"Another button" is outside the window/,
    /covers button/,
    /"Another button" is in serif/,
  ])
    expect(found).toMatch(problem);
});

for (const [name, { query, act, then }] of Object.entries(screens))
  test(name, async ({ page }) => {
    await open(page, query);
    await act?.(page);
    await then?.(page);
    expect(await look(page)).toEqual([]);
  });
