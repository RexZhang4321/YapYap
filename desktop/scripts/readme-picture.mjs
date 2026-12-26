// Draws the README's pictures of YapYap again, from the real windows:
//   node scripts/readme-picture.mjs
// They show one moment in light and dark: someone talks, the main window
// listens, and the overlay shows the words. Only the window's frame and the
// ground are drawn here. Run it on Windows, which has the right font.
import { mkdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { serveBuilt } from "./ui-fixture.mjs";

const PORT = 1423;
const SIZE = { width: 1000, height: 664 };
const file = (path) => fileURLToPath(new URL(path, import.meta.url));
const source = (png) => `data:image/png;base64,${png.toString("base64")}`;

/** What was said, and how many minutes passed until the next. */
const said = [
  [
    "The invoice went out on Tuesday. I think we should call them on Friday.",
    14,
  ],
  ["Can you send me the slides before lunch?", 5],
  ["Moving the launch to the 14th gives us one more week for testing.", 3],
];
const saying = "Thursday at three works for me. See you then.";
/** Loudness, one number for every 50 ms. */
const voice = [0.03, 0.09, 0.16, 0.12, 0.05, 0.13, 0.2, 0.14, 0.07, 0.17];

/** A window whose clock stands still and whose bars move the same every time. */
async function open(browser, path, colorScheme, viewport) {
  const page = await browser.newPage({
    viewport,
    colorScheme,
    deviceScaleFactor: 2,
  });
  await page.addInitScript(() => {
    let seed = 7;
    Math.random = () =>
      (seed = (seed * 16_807) % 2_147_483_647) / 2_147_483_647;
  });
  await page.clock.install({ time: new Date("2026-01-01T10:00:00") });
  await page.clock.pauseAt(new Date("2026-01-01T10:00:01"));
  await page.goto(`http://127.0.0.1:${PORT}/${path}`);
  return page;
}

async function mainWindow(browser, colorScheme) {
  const page = await open(browser, "", colorScheme, {
    width: 600,
    height: 500,
  });
  await page.waitForFunction(() => fake.shortcuts.length > 0);
  const talk = async () => {
    await page.evaluate(() => fake.press());
    for (const level of voice) {
      await page.clock.runFor(50);
      await page.evaluate((rms) => fake.hear(rms), level);
    }
    await page.clock.runFor(50);
  };
  for (const [words, minutes] of said) {
    await page.evaluate(
      (text) => Object.assign(fake, { said: text, recorded: text }),
      words,
    );
    await talk();
    await page.evaluate(() => fake.release());
    await page.clock.runFor(minutes * 60_000);
  }
  await talk();
  return page.screenshot({ animations: "disabled" });
}

async function overlay(browser, colorScheme) {
  const page = await open(browser, "overlay.html", colorScheme, SIZE);
  await page.waitForFunction(() => fake.count("overlay_snapshot") > 0);
  const words = saying.split(" ");
  for (let count = 0; count <= words.length; count++) {
    await page.evaluate((snapshot) => fake.emit("overlay-state", snapshot), {
      epoch: 1,
      revision: count + 1,
      phase: "listening",
      text: words.slice(0, count).join(" "),
      hint: "",
      keys: [],
      tone: "voice",
      learned: null,
    });
    await page.evaluate(
      (rms) => fake.emit("voice-level", rms),
      voice[count % voice.length],
    );
    await page.clock.runFor(50);
  }
  return page.screenshot({ animations: "disabled", omitBackground: true });
}

const icon = source(readFileSync(file("../src/assets/app-icon.png")));
const screen = (main, pill) => `
  <style>
    :root { --ground: #dfeaeb; --bar: #fff; --ink: #13262b; --edge: rgb(9 32 38 / 0.14); --shade: rgb(9 45 54 / 0.2) }
    @media (prefers-color-scheme: dark) {
      :root { --ground: #263a40; --bar: #172124; --ink: #e8f1f2; --edge: rgb(255 255 255 / 0.12); --shade: rgb(0 0 0 / 0.45) }
    }
    body { margin: 0; background: transparent }
    .ground { position: relative; display: flow-root; height: 100vh; overflow: hidden; border-radius: 18px; background: var(--ground) }
    .window { margin: 36px auto; width: 600px; overflow: hidden; border-radius: 8px; box-shadow: 0 0 0 1px var(--edge), 0 24px 60px var(--shade) }
    .title { display: flex; align-items: center; height: 32px; background: var(--bar); color: var(--ink); font: 12px "Segoe UI Variable Text", "Segoe UI" }
    .title img { width: 16px; margin: 0 9px 0 11px }
    .title svg { width: 138px; margin-left: auto; fill: none; stroke: currentColor }
    .window > img { display: block; width: 100% }
    .overlay { position: absolute; inset: 0; width: 100% }
  </style>
  <div class="ground">
    <div class="window">
      <div class="title">
        <img src="${icon}" />YapYap
        <svg viewBox="0 0 138 32"><path d="M18 16.5h10m82.5-5 9 9m0-9-9 9" /><rect x="64.5" y="11.5" width="9" height="9" rx="1.5" /></svg>
      </div>
      <img src="${main}" />
    </div>
    <img class="overlay" src="${pill}" />
  </div>`;

const server = await serveBuilt(PORT, "windows");
const browser = await chromium.launch({
  channel: process.env.YAPYAP_UI_CHANNEL ?? "chrome",
});
try {
  mkdirSync(file("../../docs/images"), { recursive: true });
  for (const colorScheme of ["light", "dark"]) {
    const [main, pill] = await Promise.all([
      mainWindow(browser, colorScheme),
      overlay(browser, colorScheme),
    ]);
    const page = await browser.newPage({
      viewport: SIZE,
      colorScheme,
      deviceScaleFactor: 2,
    });
    await page.setContent(screen(source(main), source(pill)));
    await page.screenshot({
      path: file(`../../docs/images/yapyap-${colorScheme}.png`),
      omitBackground: true,
    });
  }
} finally {
  await browser.close();
  await server.close();
}
