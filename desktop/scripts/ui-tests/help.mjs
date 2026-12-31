// What the UI tests share: opening the windows, dictating into them, and a
// look at a whole screen for things no single test would notice.
import { expect, test as base } from "@playwright/test";

export { expect };

export const test = base.extend({
  platform: async ({}, use, { project }) => use(project.name),
  /** A page that must not complain, also not about the content policy. */
  page: async ({ page }, use) => {
    const complaints = [];
    page.on("pageerror", (error) => complaints.push(String(error)));
    page.on("console", (message) => {
      // Browsers ask every page for an icon.
      if (message.location().url.endsWith("/favicon.ico")) return;
      if (["error", "warning"].includes(message.type()))
        complaints.push(message.text());
    });
    await use(page);
    expect(complaints).toEqual([]);
  },
});

/** Opens the main window, once it has something to show. */
export async function open(page, query = "") {
  await page.goto(`/${query}`);
  await page.getByRole("main").waitFor();
}

export const press = (page) => page.evaluate(() => fake.press());
export const release = (page) => page.evaluate(() => fake.release());

/** Starts talking and keeps the shortcut held. */
export async function talk(page, seconds = 1) {
  const before = await page.evaluate(() => fake.count("start_native_capture"));
  await press(page);
  await page.waitForFunction(
    (count) => fake.count("start_native_capture") > count,
    before,
  );
  // Let the page hear that the microphone is on.
  await page.evaluate(async (levels) => {
    await new Promise((resolve) => setTimeout(resolve));
    for (let i = 0; i < levels; i++) fake.hear(0.06 + 0.05 * Math.sin(i));
  }, seconds * 20);
}

/** One dictation, from pressing the shortcut to the words in the list. */
export async function say(page, words, { tidied = null, seconds = 1 } = {}) {
  await page.evaluate(
    ([said, text]) => {
      fake.said = said;
      fake.recorded = said;
      fake.tidied = text;
    },
    [words, tidied],
  );
  await talk(page, seconds);
  // Shorter presses don't count as talking.
  await page.waitForTimeout(400);
  await release(page);
  await page.waitForFunction(
    () =>
      fake.overlay.phase !== "working" && fake.overlay.phase !== "listening",
  );
}

/** A recording OpenAI doesn't turn into words, for this reason. */
export async function fail(page, code, seconds = 6) {
  await page.evaluate((reason) => {
    fake.answer("finish_live_stream", ({ streamId } = {}) =>
      setTimeout(() =>
        fake.live({ kind: "error", code: "live_disconnected" }, streamId),
      ),
    );
    fake.refuse("transcribe_recording", reason);
  }, code);
  await say(page, "", { seconds });
}

export const fonts = (page) => page.evaluate(foreign);

/** What is wrong with the whole screen, in words a person can act on. */
export async function look(page) {
  const problems = [];
  const add = (where, found) =>
    problems.push(...found.map((text) => `${where}: ${text}`));
  for (const [width, height] of [
    [600, 640],
    [400, 430],
    [1200, 900],
  ]) {
    await page.setViewportSize({ width, height });
    add(`${width}×${height}`, await page.evaluate(misplaced));
  }
  await page.setViewportSize({ width: 600, height: 640 });
  for (const colorScheme of ["light", "dark"]) {
    // Without fading, the new colours are there at once.
    await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
    add(colorScheme, await page.evaluate(faint));
  }
  add("names", await page.evaluate(nameless));
  add("fonts", await page.evaluate(foreign));
  return problems;
}

// ---- These run in the page ----

/** Controls outside the window, on top of each other, or cut off. */
function misplaced() {
  const found = [];
  const name = (element) =>
    `${element.tagName.toLowerCase()} "${(element.getAttribute("aria-label") ?? element.textContent).trim().slice(0, 40)}"`;
  const page = document.documentElement;
  if (page.scrollWidth > innerWidth) found.push("scrolls sideways");
  if (page.scrollHeight > innerHeight) found.push("the whole window scrolls");
  for (const area of document.querySelectorAll("main"))
    if (area.scrollWidth > area.clientWidth)
      found.push("the page scrolls sideways");

  const shown = [
    ...document.querySelectorAll("button, input, select, textarea"),
  ]
    .filter((element) => element.checkVisibility())
    .map((element) => ({ element, box: element.getBoundingClientRect() }));
  for (const { element, box } of shown) {
    if (box.left < 0 || box.right > innerWidth + 0.5)
      if (!element.closest("nav"))
        found.push(`${name(element)} is outside the window`);
    if (box.width < 16 || box.height < 16)
      found.push(`${name(element)} is tiny`);
    const cut = [element, ...element.querySelectorAll("*")].find(
      (part) =>
        part.scrollWidth > part.clientWidth + 1 &&
        part.clientWidth > 0 &&
        part.tagName !== "svg" &&
        getComputedStyle(part).textOverflow !== "ellipsis",
    );
    if (cut && !element.matches("input, textarea"))
      found.push(`${name(element)} is cut off`);
  }
  for (const [index, one] of shown.entries())
    for (const other of shown.slice(index + 1)) {
      const across =
        Math.min(one.box.right, other.box.right) -
        Math.max(one.box.left, other.box.left);
      const down =
        Math.min(one.box.bottom, other.box.bottom) -
        Math.max(one.box.top, other.box.top);
      // What scrolled away under the footer isn't in anyone's way.
      const together =
        one.element.closest("main") === other.element.closest("main");
      if (together && across > 1 && down > 1)
        found.push(`${name(one.element)} covers ${name(other.element)}`);
    }
  return found;
}

/** Text and pictures that don't stand out enough (WCAG AA). */
function faint() {
  const found = [];
  const canvas = document
    .createElement("canvas")
    .getContext("2d", { willReadFrequently: true });
  const rgba = (colour) => {
    canvas.clearRect(0, 0, 1, 1);
    canvas.fillStyle = colour;
    canvas.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = canvas.getImageData(0, 0, 1, 1).data;
    return [r, g, b, a / 255];
  };
  const over = (top, bottom, opacity = 1) => {
    const alpha = top[3] * opacity;
    return [0, 1, 2]
      .map((i) => top[i] * alpha + bottom[i] * (1 - alpha))
      .concat(1);
  };
  const light = (colour) =>
    colour.slice(0, 3).reduce((sum, value, i) => {
      const part = value / 255;
      const linear =
        part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
      return sum + linear * [0.2126, 0.7152, 0.0722][i];
    }, 0);
  const contrast = (one, other) => {
    const [low, high] = [light(one), light(other)].sort((a, b) => a - b);
    return (high + 0.05) / (low + 0.05);
  };
  const lineage = (element) => {
    const all = [];
    for (let at = element; at; at = at.parentElement) all.unshift(at);
    return all;
  };
  const behind = (element) =>
    lineage(element).reduce(
      (colour, at) => over(rgba(getComputedStyle(at).backgroundColor), colour),
      [255, 255, 255, 1],
    );
  const opacity = (element) =>
    lineage(element).reduce(
      (all, at) => all * Number(getComputedStyle(at).opacity),
      1,
    );
  const check = (element, colour, what, needed) => {
    const strength = opacity(element);
    // Shown when pointed at, or switched off.
    if (strength === 0 || element.closest(":disabled")) return;
    const ground = behind(element);
    const ratio = contrast(over(rgba(colour), ground, strength), ground);
    if (ratio < needed)
      found.push(`${what} has a contrast of ${ratio.toFixed(2)}`);
  };

  const words = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (words.nextNode()) {
    const text = words.currentNode.textContent.trim();
    const element = words.currentNode.parentElement;
    if (!text || !element.checkVisibility() || element.closest("option"))
      continue;
    const { color, fontSize, fontWeight } = getComputedStyle(element);
    const size = parseFloat(fontSize);
    const large = size >= 24 || (size >= 18.66 && Number(fontWeight) >= 700);
    check(element, color, `"${text.slice(0, 40)}"`, large ? 3 : 4.5);
  }
  for (const shape of document.querySelectorAll("svg > *")) {
    const { stroke, fill } = getComputedStyle(shape);
    const place = shape.closest("button, li, .option, main");
    check(
      shape,
      stroke === "none" ? fill : stroke,
      `a picture in "${place.textContent.trim().slice(0, 40)}"`,
      3,
    );
  }
  for (const element of document.querySelectorAll(":placeholder-shown"))
    check(
      element,
      getComputedStyle(element, "::placeholder").color,
      `"${element.placeholder}"`,
      4.5,
    );
  return found;
}

/** Text in another font than the rest of the window. */
function foreign() {
  const first = (element) => getComputedStyle(element).fontFamily.split(",")[0];
  const usual = first(document.documentElement);
  return [...document.querySelectorAll("body *")]
    .filter(
      (element) => element.checkVisibility() && element.textContent.trim(),
    )
    .filter(
      (element) =>
        ![usual, '"Segoe UI Variable Display"'].includes(first(element)),
    )
    .map(
      (element) =>
        `"${element.textContent.trim().slice(0, 40)}" is in ${first(element)}`,
    );
}

/** Controls a screen reader can't say the name of. */
function nameless() {
  const label = (element) =>
    element.getAttribute("aria-label") ??
    (element.getAttribute("aria-labelledby") ?? "")
      .split(" ")
      .map((id) => document.getElementById(id)?.textContent ?? "")
      .join(" ");
  return [
    ...document.querySelectorAll(
      "button, input, select, textarea, a, progress",
    ),
  ]
    .filter((element) => !(label(element) || element.textContent).trim())
    .map((element) => element.outerHTML);
}
