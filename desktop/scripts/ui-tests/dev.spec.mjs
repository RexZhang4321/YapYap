// Dev-build-only Settings panel: speech model switch and recent timings.
import { expect, look, open, say, test } from "./help.mjs";

const button = (page, name) => page.getByRole("button", { name, exact: true });
const stored = (page) =>
  page.evaluate(() =>
    JSON.parse(localStorage.getItem("com.jingxuan-zhang.yapyap/preferences")),
  );

test("Dev tab appears last in dev builds, persists speech model, warns when Tidy up is off, and records recent timings without dictated text", async ({
  page,
}) => {
  await open(page);
  await button(page, "Settings").click();
  const tabs = page.locator("nav button");
  await expect(tabs).toHaveText([
    "General",
    "Dictation",
    "Vocabulary",
    "Advanced",
    "Dev",
  ]);

  await button(page, "Dev").click();
  const mini = page.getByRole("radio", {
    name: "GPT Realtime 2.1 mini",
    exact: true,
  });
  const full = page.getByRole("radio", {
    name: "GPT Realtime 2.1",
    exact: true,
  });
  const live = page.getByRole("radio", {
    name: "Live model and clean-up",
    exact: true,
  });
  await expect(mini).toBeChecked();
  await expect(
    page.getByText("Nothing yet since YapYap opened."),
  ).toBeVisible();

  await live.check();
  await expect(live).toBeChecked();
  expect((await stored(page)).engine).toBe("live");

  await page.reload();
  await button(page, "Settings").click();
  await button(page, "Dev").click();
  await expect(live).toBeChecked();

  await mini.check();
  await expect(mini).toBeChecked();
  expect((await stored(page)).engine).toBe("realtime-mini");

  // Dictate with GPT Realtime 2.1 mini (self-correction triggers tidying).
  await button(page, "Back").click();
  await page.evaluate(() => {
    fake.realtimeSaid = "Secret phrase, no wait, second secret.";
    fake.tidied = "Second secret.";
  });
  await say(page, "Secret phrase, no wait, second secret.", {
    tidied: "Second secret.",
  });

  // Dictate again with realtime failing so it falls back to the live model.
  await page.evaluate(() => {
    fake.realtimeError = "live_disconnected";
    fake.said = "Another private phrase.";
    fake.tidied = null;
  });
  await say(page, "Another private phrase.");

  // Dictate when clean-up fails: "tidied" must not appear on that row.
  await page.evaluate(() => {
    fake.realtimeError = null;
    fake.realtimeSaid = "Ship Friday. Actually, make that Monday.";
    fake.refuse("cleanup_transcript", "cleanup_timeout");
  });
  await say(page, "Ship Friday. Actually, make that Monday.");
  await page.evaluate(() => {
    fake.realtimeSaid = null;
    fake.answer("cleanup_transcript", ({ text }) => fake.tidied ?? text);
  });

  await button(page, "Settings").click();
  await button(page, "Advanced").click();
  await button(page, "Details").click();
  await expect(page.locator(".rows")).toContainText("Realtime reply");

  await button(page, "Dev").click();
  const rows = page.locator(".rows li");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText("GPT Realtime 2.1 mini");
  await expect(rows.nth(0)).not.toContainText("tidied");
  await expect(rows.nth(1)).toContainText("GPT Realtime 2.1 mini");
  await expect(rows.nth(1)).toContainText("fell back to the live model");
  await expect(rows.nth(2)).toContainText("GPT Realtime 2.1 mini");
  await expect(rows.nth(2)).toContainText("tidied");
  const panelText = await page.locator("main.panel").innerText();
  expect(panelText.toLowerCase()).not.toContain("secret");
  expect(panelText.toLowerCase()).not.toContain("private");

  // Switching Show words while I talk off with a realtime model shows the noise note.
  await button(page, "Dictation").click();
  await page.getByRole("switch", { name: "Show words while I talk" }).click();
  await button(page, "Dev").click();
  await expect(
    page.getByText(
      "Show words while I talk is off, so noise without speech can turn into made-up text.",
    ),
  ).toBeVisible();

  // Switching to Live model and clean-up hides the live-words-off note.
  await live.check();
  await expect(page.getByText(/noise without speech/)).toHaveCount(0);
  await full.check();
  await expect(page.getByText(/noise without speech/)).toBeVisible();

  // Switching Double-check to Always shows the Always note instead of the noise note.
  await button(page, "Dictation").click();
  await button(page, "Always").click();
  await button(page, "Dev").click();
  await expect(
    page.getByText(/Double-check the full recording is set to Always/),
  ).toBeVisible();
  await expect(page.getByText(/noise without speech/)).toHaveCount(0);

  // Switching Tidy up what I say off with Always on mentions both; with When needed, only Tidy up.
  await button(page, "Dictation").click();
  await page.getByRole("switch", { name: "Tidy up what I say" }).click();
  await button(page, "Dev").click();
  await expect(page.getByText(/Tidy up what I say is off/)).toBeVisible();
  await expect(page.getByText(/Always/)).toBeVisible();
  await button(page, "Dictation").click();
  await button(page, "When needed").click();
  await button(page, "Dev").click();
  await expect(
    page.getByText(
      "Tidy up what I say is off, so the live model is used until it is on.",
    ),
  ).toBeVisible();
  await expect(page.getByText(/noise without speech/)).toHaveCount(0);
  expect((await stored(page)).engine).toBe("realtime");

  // Whole-screen layout, contrast, font, and accessible-name check.
  expect(await look(page)).toEqual([]);
});

test("Dev tab shows Words on your screen with picked words, counts, duration, and plain-English skip reasons", async ({
  page,
}) => {
  await open(page);
  await button(page, "Settings").click();
  await button(page, "Dev").click();
  await expect(page.getByText("Words on your screen")).toBeVisible();
  await expect(
    page.getByText("No screen read yet since YapYap opened."),
  ).toBeVisible();

  // After a dictation that read visible text and picked words:
  await button(page, "Back").click();
  await page.evaluate(() => {
    fake.screenWords = {
      words: ["liveTranscription.ts", "Priya", "HAN-69"],
      charsRead: 1420,
      tookMs: 28,
      reason: null,
    };
  });
  await say(page, "Check liveTranscription.ts with Priya.");
  await button(page, "Settings").click();
  await button(page, "Dev").click();
  await expect(page.getByText("3 words · 1,420 chars read · 28 ms")).toBeVisible();
  const chips = page.getByRole("list", {
    name: "Words picked from the screen",
  });
  await expect(chips.locator("li")).toHaveText([
    "liveTranscription.ts",
    "Priya",
    "HAN-69",
  ]);
  expect(await look(page)).toEqual([]);

  // When nothing was read (e.g. private app): shows plain-English reason and no chips.
  await button(page, "Back").click();
  await page.evaluate(() => {
    fake.screenWords = {
      words: [],
      charsRead: 0,
      tookMs: 2,
      reason: "Skipped because this app is on the private list.",
    };
  });
  await say(page, "In a password manager.");
  await button(page, "Settings").click();
  await button(page, "Dev").click();
  await expect(page.getByText("0 words · 0 chars read · 2 ms")).toBeVisible();
  await expect(
    page.getByText("Skipped because this app is on the private list."),
  ).toBeVisible();
  await expect(
    page.getByRole("list", { name: "Words picked from the screen" }),
  ).toHaveCount(0);
  expect(await look(page)).toEqual([]);
});
