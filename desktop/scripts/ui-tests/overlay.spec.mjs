// The overlay's own window: what the pill looks like for everything it's told.
import {
  keptNotice,
  microphoneNotice,
  refusedNotice,
} from "../../src/messages.ts";
import { expect, fonts, test } from "./help.mjs";

const nothing = {
  phase: "hidden",
  text: "",
  hint: "",
  keys: [],
  tone: "voice",
  learned: null,
};
let revision = 0;

test.use({ viewport: { width: 560, height: 170 }, reducedMotion: "reduce" });
test.beforeEach(async ({ page }) => {
  revision = 0;
  await page.goto("/overlay.html");
  await page.waitForFunction(() => fake.count("overlay_snapshot") === 1);
});

const show = (page, content) =>
  page.evaluate((snapshot) => fake.emit("overlay-state", snapshot), {
    epoch: 1,
    revision: ++revision,
    ...nothing,
    ...content,
  });
const pill = (page) => page.locator(".pill").boundingBox();

/** Words that are cut off, or a pill that leaves its window. */
const cut = (page) =>
  page.evaluate(() => {
    const box = (name) => document.querySelector(name).getBoundingClientRect();
    const [pill, words, flow] = [".pill", ".words", ".flow"].map(box);
    const found = [];
    if (pill.left < 0 || pill.right > innerWidth || pill.top < 0)
      found.push("the pill leaves the window");
    if (flow.height > words.height + 0.5) found.push("lines are missing");
    if (document.querySelector(".flow").scrollWidth > Math.ceil(words.width))
      found.push("a line is cut off");
    if (words.right > pill.right - 12 || words.top < pill.top + 6)
      found.push("words touch the edge");
    return found;
  });

test("the pill only grows while someone talks, and always shows the newest words", async ({
  page,
}) => {
  await show(page, { phase: "listening" });
  const first = await pill(page);
  expect(first.width).toBe(136);
  const said =
    "Thursday at three works for me and I would like to finish the onboarding screens first so that we have something real to show before we look at the rest of the plan together".split(
      " ",
    );
  let last = first;
  for (let count = 1; count <= said.length; count++) {
    // Now and then a word is heard differently, and becomes shorter.
    const words = said
      .slice(0, count)
      .with(-1, count % 5 ? said[count - 1] : "a");
    await show(page, { phase: "listening", text: words.join(" ") });
    const now = await pill(page);
    expect(now.width).toBeGreaterThanOrEqual(last.width);
    expect(now.height).toBeGreaterThanOrEqual(last.height);
    // It stands still: centred, on the same line.
    expect(now.y + now.height).toBe(first.y + first.height);
    expect(Math.abs(now.x + now.width / 2 - 280)).toBeLessThanOrEqual(0.5);
    const newest = await page.locator(".flow b").last().boundingBox();
    expect(newest.y + newest.height).toBeLessThanOrEqual(now.y + now.height);
    expect(newest.y).toBeGreaterThanOrEqual(now.y);
    last = now;
  }
  await expect(page.locator(".flow b:not(.settled)")).toHaveCount(2);
  // Letting go changes nothing about its size.
  await show(page, { phase: "working", text: said.with(-1, "a").join(" ") });
  expect(await pill(page)).toEqual(last);
  await expect(page.locator(".flow b:not(.settled)")).toHaveCount(0);
  await show(page, { phase: "working", text: "Still working…" });
  expect((await pill(page)).width).toBeLessThan(last.width);
  expect(await cut(page)).toEqual([]);
  // The next dictation starts small again.
  await show(page, { phase: "listening" });
  expect((await pill(page)).width).toBe(136);
});

test("every message fits, with the keys and without", async ({
  page,
  platform,
}) => {
  const caps =
    platform === "macos"
      ? ["⌃", "⌥", "⇧", "⌘", "F12"]
      : ["Ctrl", "Alt", "Shift", "Win", "Page Down"];
  const reasons = [
    "nowhere_to_paste",
    "focus_changed",
    "caret_moved",
    "accessibility_denied",
    "modifiers_held",
    "clipboard_busy",
    "paste_uncertain",
    "unavailable",
  ];
  const failures = [
    "key_missing",
    "credential_access_denied",
    "live_unauthorized",
    "live_forbidden",
    "live_rate_limited",
    "validation_network_failed",
    "live_timeout",
    "live_incomplete",
    "transcription_empty",
    "transcription_audio_too_large",
    "other",
  ];
  const notices = [
    ...reasons.map((code) => refusedNotice(`insertion_${code}`, "id")),
    ...failures.map(keptNotice),
    ...["denied", "unavailable", "start_failed"].map((code) =>
      microphoneNotice(`microphone_${code}`),
    ),
    {
      text: "Your saved key is locked.",
      hint: "Open YapYap to unlock it.",
      tone: "warn",
    },
    {
      text: "Your words are ready.",
      hint: "Click a text box, then press",
      keys: true,
      tone: "voice",
    },
    {
      text: "Your microphone disconnected.",
      hint: "That's what YapYap heard until then.",
      tone: "warn",
    },
  ];
  for (const { text, hint = "", keys, tone } of notices) {
    await show(page, {
      phase: "notice",
      text,
      hint,
      keys: keys ? caps : [],
      tone,
    });
    await expect(page.locator(".flow")).toContainText(text);
    expect(await cut(page), text).toEqual([]);
    const said = await page.getByRole("status").textContent();
    expect(said).toContain(text);
    expect(said).toContain(hint);
  }
  expect(await fonts(page)).toEqual([]);
});

test("a learned word shows what it replaces", async ({ page }) => {
  await show(page, {
    phase: "notice",
    text: "Priya",
    learned: { heard: "Preeya", meant: "Priya" },
  });
  await expect(page.locator(".flow")).toHaveText("Learned: Preeya Priya");
  await expect(page.locator(".flow s")).toHaveText("Preeya");
  await expect(page.locator(".pill")).toHaveClass(/learned/);
  expect(await cut(page)).toEqual([]);
  // Only the capitals were wrong: nothing to strike out.
  await show(page, {
    phase: "notice",
    text: "YapYap",
    learned: { heard: "yapyap", meant: "YapYap" },
  });
  await expect(page.locator(".flow")).toHaveText("Learned: YapYap");
  await expect(page.getByRole("status")).toHaveText("Learned YapYap");
  const long = "Donaudampfschifffahrtsgesellschaftskapitän ".repeat(3).trim();
  await show(page, {
    phase: "notice",
    text: long,
    learned: { heard: long.toUpperCase(), meant: long },
  });
  expect(await cut(page)).toEqual([]);
});

test("pasted words leave a tick, and then nothing", async ({ page }) => {
  await show(page, { phase: "listening", text: "Hello there" });
  await show(page, { phase: "done" });
  const { width, height } = await pill(page);
  expect([width, height]).toEqual([44, 44]);
  await expect(page.locator(".words")).toHaveCSS("opacity", "0");
  await expect(page.locator(".bars")).toHaveCSS("opacity", "0");
  await expect(page.locator(".tick")).toHaveCSS("stroke-dashoffset", "0px");
  await show(page, { phase: "hidden" });
  await expect(page.locator(".pill")).toHaveCSS("opacity", "0");
});

/** What of the pill can be seen, and in which colour. */
const look = () => {
  const style = (name) => getComputedStyle(document.querySelector(name));
  return {
    width: style(".pill").width,
    tick: style(".tick").strokeDashoffset,
    bars: style(".bars").opacity,
    colour: style(".bars i").backgroundColor,
    words: style(".words").opacity,
  };
};

test("the pill fades out the way it looked", async ({ page }) => {
  await show(page, { phase: "listening" });
  const fresh = await page.evaluate(look);
  for (const content of [
    { phase: "done" },
    { phase: "working", text: "Still working…" },
    { phase: "notice", text: "Your key was refused.", tone: "warn" },
    {
      phase: "notice",
      text: "Priya",
      learned: { heard: "Preeya", meant: "Priya" },
    },
  ]) {
    await show(page, { phase: "listening", text: "Hello there" });
    await show(page, content);
    const shown = await page.evaluate(look);
    expect(shown).not.toEqual(fresh);
    await show(page, { phase: "hidden" });
    expect(await page.evaluate(look)).toEqual(shown);
    // Nothing of it is left in what comes next.
    await show(page, { phase: "listening" });
    expect(await page.evaluate(look)).toEqual(fresh);
  }
});

test("what comes next starts without the last tick", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  for (const next of ["listening", "notice"]) {
    await show(page, { phase: "listening" });
    await show(page, { phase: "done" });
    const tick = page.locator(".tick");
    await expect(tick).toHaveCSS("stroke-dashoffset", "0px");
    await show(page, { phase: "hidden" });
    await show(page, { phase: next, text: "Hello there" });
    // Right away, and not once an animation is over.
    await expect(tick).toHaveCSS("stroke-dashoffset", "22px", { timeout: 1 });
    await show(page, { phase: "hidden" });
  }
});

for (const reducedMotion of ["reduce", "no-preference"])
  test(`the bars follow the voice, and rest without it (motion: ${reducedMotion})`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion });
    const bars = () =>
      page
        .locator(".bars i:not(.outer)")
        .evaluateAll((all) =>
          all.map((bar) => bar.getBoundingClientRect().height),
        );
    const tallest = async () => Math.max(...(await bars()));
    const hear = async (rms, tall) => {
      // A voice goes on. After a single syllable the bars soon rest again.
      await page.evaluate((level) => {
        clearInterval(window.voice);
        window.voice = setInterval(() => fake.emit("voice-level", level), 40);
      }, rms);
      await expect.poll(async () => tall(await tallest())).toBe(true);
    };
    await show(page, { phase: "listening" });
    await hear(0.002, (height) => height > 3 && height < 10);
    await hear(0.15, (height) => height > 14);
    await hear(0.002, (height) => height < 10);
    // Next to words, they are the icon: high in the middle.
    await show(page, { phase: "listening", text: "Hello there" });
    await hear(0.15, (height) => height > 14);
    await show(page, { phase: "working", text: "Hello there" });
    if (reducedMotion === "reduce") {
      const [first, second, middle, fourth, last] = await bars();
      expect(middle).toBeGreaterThan(second);
      expect(second).toBeGreaterThan(first);
      expect([fourth, last]).toEqual([second, first]);
    }
    await show(page, {
      phase: "notice",
      text: "Didn't catch that. Try again.",
      tone: "quiet",
    });
    await expect.poll(tallest).toBeLessThan(5);
  });

test("an older snapshot never replaces a newer one", async ({ page }) => {
  await show(page, { phase: "listening" });
  await show(page, { phase: "working" });
  await page.evaluate((old) => fake.emit("overlay-state", old), {
    epoch: 1,
    revision: 1,
    ...nothing,
    phase: "listening",
  });
  await expect(page.locator(".pill")).toHaveAttribute("data-phase", "working");
});
