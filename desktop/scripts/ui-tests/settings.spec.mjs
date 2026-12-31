// Settings with a real mouse and keyboard.
import { expect, open, press, release, say, talk, test } from "./help.mjs";

const button = (page, name) => page.getByRole("button", { name, exact: true });
const stored = (page) =>
  page.evaluate(() =>
    JSON.parse(localStorage.getItem("com.jingxuan-zhang.yapyap/preferences")),
  );
/** What YapYap has registered right now. */
const shortcuts = (page) => page.evaluate(() => fake.shortcuts);
async function settings(page, panel) {
  await open(page);
  await button(page, "Settings").click();
  if (panel) await button(page, panel).click();
}

test("a new shortcut is chosen by pressing it", async ({ page, platform }) => {
  await settings(page);
  const keys = page.locator(".option .keys");
  await button(page, "Change").click();
  await expect(page.getByText("Press the new keys.")).toBeVisible();
  expect(await shortcuts(page)).toEqual([]);
  await page.keyboard.press("k");
  await expect(page.getByText(/together with another key\.$/)).toBeVisible();
  const [modifier, name, caps] =
    platform === "macos"
      ? ["Meta", "Shift+Super+K", ["⇧", "⌘", "K"]]
      : ["Control", "Ctrl+Shift+K", ["Ctrl", "Shift", "K"]];
  await page.keyboard.down(modifier);
  await page.keyboard.down("Shift");
  await page.keyboard.down("k");
  await expect(keys.locator("kbd")).toHaveCount(3);
  // Only once the keys are up, or it would start a dictation right away.
  expect(await shortcuts(page)).toEqual([]);
  await page.keyboard.up("k");
  await page.keyboard.up("Shift");
  await page.keyboard.up(modifier);
  await expect(button(page, "Change")).toBeVisible();
  expect(await shortcuts(page)).toEqual([name]);
  expect((await stored(page)).shortcut).toBe(name);
  expect(
    await keys
      .locator("kbd")
      .evaluateAll((all) =>
        all.map(
          (cap) =>
            cap.textContent ||
            cap.querySelector("svg").getAttribute("aria-label"),
        ),
      ),
  ).toHaveLength(caps.length);

  await button(page, "Change").click();
  await page.keyboard.press("k");
  await page.keyboard.press("Escape");
  await expect(button(page, "Change")).toBeVisible();
  await expect(page.getByText("Works in other apps too.")).toBeVisible();
  expect(await shortcuts(page)).toEqual([name]);
});

test("a shortcut another app has isn't taken over", async ({ page }) => {
  await settings(page);
  const before = await shortcuts(page);
  await page.evaluate(() => fake.taken.push("Ctrl+Alt+K"));
  await button(page, "Change").click();
  await page.keyboard.press("Control+Alt+k");
  await expect(
    page.getByText(
      /^Another app already uses (Ctrl\+Alt|Control\+Option)\+K\.$/,
    ),
  ).toBeVisible();
  expect(await shortcuts(page)).toEqual(before);
  expect(await page.evaluate(() => fake.count("start_native_capture"))).toBe(0);
});

test("keys that never arrive because another app has them are explained", async ({
  page,
}) => {
  await settings(page);
  await button(page, "Change").click();
  await expect(page.getByText("Press the new keys.")).toBeVisible();
  // Windows still tells YapYap that the key came up, before the others or after.
  const comesUp = (held) =>
    page.evaluate(
      (down) =>
        dispatchEvent(
          new KeyboardEvent("keyup", {
            code: "F9",
            key: "F9",
            ctrlKey: down,
            altKey: down,
          }),
        ),
      held,
    );
  const taken = page.getByText(
    /^Another app already uses (Ctrl\+Alt|Control\+Option)\+F9\.$/,
  );
  const missing = page.getByText(/^No other key arrived\./);
  await page.keyboard.down("Control");
  await page.keyboard.down("Alt");
  await comesUp(true);
  await expect(taken).toBeVisible();
  await page.keyboard.up("Alt");
  await page.keyboard.up("Control");
  await expect(taken).toBeVisible();
  // The Mac says nothing at all.
  await page.keyboard.press("Control+Alt");
  await expect(missing).toBeVisible();
  await comesUp(false);
  await expect(taken).toBeVisible();
  // It's still choosing, and the message goes with the next keys.
  await page.keyboard.press("Control+Alt+k");
  await expect(button(page, "Change")).toBeVisible();
  await expect(taken).toBeHidden();
  expect(await shortcuts(page)).toEqual(["Ctrl+Alt+K"]);
});

test("leaving the window while choosing keeps the old shortcut", async ({
  page,
}) => {
  await settings(page);
  const before = await shortcuts(page);
  expect(before).toHaveLength(1);
  await button(page, "Change").click();
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(button(page, "Change")).toBeVisible();
  await expect.poll(() => shortcuts(page)).toEqual(before);
});

test("Tap starts with one press and stops with the next", async ({ page }) => {
  await settings(page);
  await expect(
    page.getByText("Hold the shortcut while you talk."),
  ).toBeVisible();
  await button(page, "Tap").click();
  await expect(button(page, "Tap")).toHaveAttribute("aria-pressed", "true");
  await expect(
    page.getByText("Press once to start, again to stop."),
  ).toBeVisible();
  await button(page, "Back").click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(/^Press /);
  await talk(page);
  await release(page);
  await page.waitForTimeout(400);
  await expect(page.getByText("Listening…")).toBeVisible();
  await press(page);
  await release(page);
  await expect(page.locator(".said p")).toHaveCount(1);
});

test("switches have names, work from the keyboard and are remembered", async ({
  page,
}) => {
  await settings(page, "Dictation");
  for (const [name, key] of [
    ["Show words while I talk", "showWords"],
    ["Tidy up what I say", "tidy"],
  ]) {
    const control = page.getByRole("switch", { name });
    await expect(control).toBeChecked();
    await control.focus();
    await page.keyboard.press("Space");
    await expect(control).not.toBeChecked();
    expect((await stored(page))[key]).toBe(false);
  }
  await expect(
    page.getByText("Also keeps background noise from turning into words."),
  ).toBeVisible();
  await expect(
    page.getByText("Only when the first result is missing or fails."),
  ).toBeVisible();
  await button(page, "Never").click();
  await expect(
    page.getByText("Fastest. Skips the full recording."),
  ).toBeVisible();
  await button(page, "Always").click();
  await expect(
    page.getByText("Transcribes the full recording every time. A little slower."),
  ).toBeVisible();
  await page.reload();
  await button(page, "Settings").click();
  await button(page, "Dictation").click();
  await expect(
    page.getByRole("switch", { name: "Tidy up what I say" }),
  ).not.toBeChecked();
  await expect(button(page, "Always")).toHaveAttribute("aria-pressed", "true");
});

test("the microphone can be chosen and tested, and is off otherwise", async ({
  page,
}) => {
  await settings(page);
  await expect(page.getByText("Off until you talk.")).toBeVisible();
  expect(await page.evaluate(() => fake.count("start_native_capture"))).toBe(0);
  await page.getByLabel("Microphone").selectOption("Desk microphone");
  await button(page, "Test").click();
  await expect(page.getByText("Say something…")).toBeVisible();
  await page.waitForFunction(() => fake.count("start_native_capture") === 1);
  await page.evaluate(() => fake.hear(...Array(6).fill(0.1)));
  await expect(page.getByText("It hears you.")).toBeVisible();
  const loudest = () =>
    page
      .locator(".line.test i")
      .evaluateAll((bars) =>
        Math.max(...bars.map((bar) => bar.getBoundingClientRect().height)),
      );
  await expect.poll(loudest).toBeGreaterThan(8);
  await expect(page.getByText("Off until you talk.")).toBeVisible();

  await button(page, "Test").click();
  await expect(page.getByText("Say something…")).toBeVisible();
  await button(page, "Back").click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          fake.calls
            .filter((call) => /_native_capture$/.test(call.command))
            .at(-1).command,
      ),
    )
    .toBe("clear_native_capture");
  expect(
    await page.evaluate(() =>
      fake.calls
        .filter((call) => call.command === "start_native_capture")
        .map((call) => call.args.deviceName),
    ),
  ).toEqual(["Desk microphone", "Desk microphone"]);
  await expect(page.getByTitle("Microphone")).toHaveText("Desk microphone");
});

test("a microphone is only called turned off when someone did that", async ({
  page,
  platform,
}) => {
  const row = page.locator(".option", { hasText: "Microphone" });
  await open(page, "?microphone=ask");
  await button(page, "Settings").click();
  await expect(row.getByRole("status")).toHaveText("Not allowed yet.");
  await open(page, "?microphone=blocked");
  await button(page, "Settings").click();
  await expect(row.getByRole("status")).toHaveText(
    platform === "macos"
      ? "Turned off in System Settings."
      : "Turned off in Windows Settings.",
  );
  await expect(row.getByRole("button", { name: "Allow" })).toBeVisible();
});

test("the key is checked here, and removing it asks first", async ({
  page,
}) => {
  await settings(page);
  await expect(page.getByText("Working")).toBeVisible();
  await button(page, "Remove").click();
  expect(await page.evaluate(() => fake.count("delete_api_key"))).toBe(0);
  await button(page, "Remove it?").click();
  await expect(page.getByText("None yet.")).toBeVisible();
  await button(page, "Add").click();
  await expect(page.getByLabel("OpenAI key")).toBeFocused();
  await button(page, "Where do I get a key?").click();
  expect(await page.evaluate(() => fake.calls.at(-1))).toEqual({
    command: "open_page",
    args: { page: "openai-keys" },
  });
});

test("opening at sign-in shows what the system really does", async ({
  page,
}) => {
  await settings(page);
  const control = page.getByRole("switch", { name: "Open when I sign in" });
  await control.click();
  await expect(control).toBeChecked();
  // The user switched it off in the system's settings, and only they can undo that.
  await page.evaluate(() => fake.answer("set_open_at_login", false));
  await control.click();
  await control.click();
  await expect(control).not.toBeChecked();
});

test("vocabulary: adding, removing, forgetting, and a word that is too long", async ({
  page,
}) => {
  await open(page);
  await page.evaluate(() => {
    fake.vocabulary.terms = [{ text: "Priya", learned: true, uses: 2 }];
    fake.vocabulary.corrections = [
      { heard: "Preeya", meant: "Priya", count: 3 },
    ];
  });
  await button(page, "Settings").click();
  await button(page, "Vocabulary").click();
  const field = page.getByLabel("Add a name or word");
  await field.fill("Tauri, Zhāng Wěi");
  await page.keyboard.press("Enter");
  await expect(page.locator(".chips li")).toHaveCount(2);
  await expect(field).toHaveValue("");
  await expect(field).toBeFocused();
  await field.fill("x".repeat(300));
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).not.toBeEmpty();
  await expect(field).toHaveValue("x".repeat(300));
  await button(page, "Remove Tauri").click();
  await expect(page.locator(".chips li")).toHaveCount(1);
  await button(page, "Forget").click();
  await expect(page.locator(".learned")).toHaveCount(0);
  expect(await page.evaluate(() => fake.vocabulary)).toMatchObject({
    corrections: [],
    terms: [{ text: "Zhāng Wěi" }],
  });
});

test("Advanced tells how fast it was and what happened, never what was said", async ({
  page,
}) => {
  await open(page);
  await say(page, "um a private sentence", { tidied: "A private sentence." });
  await button(page, "Settings").click();
  await button(page, "Advanced").click();
  await expect(page.getByText(/^Pasted .* after you let go\.$/)).toBeVisible();
  await button(page, "Details").click();
  await expect(page.locator(".rows li").first()).toContainText(
    "Closing the recording",
  );
  await button(page, "Open").click();
  await button(page, "Copy all").click();
  await expect(button(page, "Copied")).toBeVisible();
  const log = await page.evaluate(() => fake.copied.at(-1));
  expect(log).toMatch(/^YapYap 0\.3\.0 on (windows|macos)\n/);
  expect(log).toContain("Listening");
  expect(log.toLowerCase()).not.toContain("private");

  await button(page, "Check now").click();
  await expect(page.getByText("Up to date.")).toBeVisible();
});

test("the paste test counts down, so there is time to click somewhere", async ({
  page,
}) => {
  await page.clock.install();
  await settings(page, "Advanced");
  await button(page, "Open").click();
  await button(page, "Test a paste").click();
  await expect(page.getByText("Pasting in 5…")).toBeVisible();
  await page.clock.runFor(3000);
  await expect(page.getByText("Pasting in 2…")).toBeVisible();
  await page.clock.runFor(2100);
  await expect(
    page.getByText("It works. YapYap pasted a short line there."),
  ).toBeVisible();
  expect(await page.evaluate(() => fake.pasted.length)).toBe(1);
});

test("the menus open Settings", async ({ page }) => {
  await open(page);
  await page.evaluate(() => fake.emit("open-settings", null));
  await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
  await expect(button(page, "General")).toHaveAttribute("aria-current", "page");
  await expect(button(page, "Dev")).toHaveCount(0);
});

test("production Settings omits Dev tab and ignores stored realtime engine override", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem(
      "com.jingxuan-zhang.yapyap/preferences",
      JSON.stringify({ welcomed: true, engine: "realtime" }),
    );
  });
  await open(page);
  await button(page, "Settings").click();
  await expect(page.locator("nav button")).toHaveText([
    "General",
    "Dictation",
    "Vocabulary",
    "Advanced",
  ]);
  await button(page, "Back").click();
  await say(page, "Production stays on mini.");
  const { started, prewarmed } = await page.evaluate(() => ({
    started: fake.calls
      .filter((call) => call.command === "start_live_stream")
      .map((call) => call.args.engine)
      .sort(),
    prewarmed: fake.calls
      .filter((call) => call.command === "prewarm_live_stream")
      .flatMap((call) => call.args.engines),
  }));
  expect(started).toEqual(["live", "realtime-mini"]);
  expect(prewarmed).not.toContain("realtime");
  await button(page, "Settings").click();
  await button(page, "Dictation").click();
  await page.getByRole("switch", { name: "Show words while I talk" }).click();
  expect((await stored(page)).engine).toBe("realtime-mini");
});

test("Use words on my screen defaults on, toggles independently, and is explained in What YapYap sends to OpenAI", async ({
  page,
}) => {
  await settings(page, "Dictation");
  const appMatch = page.getByRole("switch", { name: "Match the app I'm in" });
  const screenWords = page.getByRole("switch", {
    name: "Use words on my screen",
  });
  await expect(screenWords).toBeChecked();
  await expect(
    page.getByText(
      "Helps with names and code. Only the unusual words are sent to OpenAI.",
    ),
  ).toBeVisible();

  // Turning off "Match the app I'm in" leaves "Use words on my screen" on.
  await appMatch.click();
  await expect(appMatch).not.toBeChecked();
  await expect(screenWords).toBeChecked();

  // Turning off "Use words on my screen" saves immediately.
  await screenWords.click();
  await expect(screenWords).not.toBeChecked();
  expect(await page.evaluate(() => fake.vocabulary.screenWords)).toBe(false);
  expect(await page.evaluate(() => fake.vocabulary.appContext)).toBe(false);

  await button(page, "What YapYap sends to OpenAI").click();
  const sends = page.locator(".sends ul");
  await expect(sends).toContainText(
    "With Use words on my screen on, up to 40 unusual words from the window you're in, like names and file names. The rest of the text stays on your device. Anything that looks like a password or key is left out, but YapYap can't recognise every one.",
  );
});
