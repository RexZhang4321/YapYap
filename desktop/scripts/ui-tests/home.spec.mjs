// The main window with a real mouse, keyboard and cursor. What dictation does
// in detail is tested without a browser, in dictations.test.mjs.
import {
  expect,
  fail,
  open,
  press,
  release,
  say,
  talk,
  test,
} from "./help.mjs";

const heading = (page) => page.getByRole("heading", { level: 1 });
const button = (page, name) => page.getByRole("button", { name });

test("a dictation goes through native code and into the list", async ({
  page,
}) => {
  await open(page);
  await expect(heading(page)).toHaveText(/^Hold .*D and talk\.$/);
  await talk(page);
  await expect(page.getByText("Listening…")).toBeVisible();
  await page.evaluate(() => fake.words("Let's meet"));
  await expect
    .poll(() => page.evaluate(() => fake.overlay.text))
    .toBe("Let's meet");
  await page.waitForTimeout(400);
  await release(page);
  await expect(page.locator(".said p")).toHaveText(
    "Let's meet at ten on Friday.",
  );
  await expect(page.getByText("Not pasted")).toHaveCount(0);

  const { pasted, phases, order } = await page.evaluate(() => ({
    pasted: fake.pasted,
    phases: fake.calls
      .filter((call) => call.command === "update_overlay")
      .map((call) => call.args.snapshot.phase)
      .filter((phase, index, all) => phase !== all[index - 1]),
    order: fake.calls.map((call) => call.command),
  }));
  expect(pasted).toEqual(["Let's meet at ten on Friday."]);
  expect(phases.slice(-4)).toEqual(["hidden", "listening", "working", "done"]);
  // Nothing was sent twice, and the microphone is off again.
  expect(order.filter((name) => name === "transcribe_recording")).toEqual([]);
  expect(order.lastIndexOf("clear_native_capture")).toBeGreaterThan(
    order.indexOf("start_native_capture"),
  );
});

test("the keys on screen work like the real ones, by mouse and by keyboard", async ({
  page,
}) => {
  await open(page);
  const keys = button(page, /^Hold (Ctrl|Option)/);
  await keys.hover();
  await page.mouse.down();
  await expect(page.getByText("Listening…")).toBeVisible();
  await page.evaluate(() => fake.hear(0.1));
  // Moving away while talking doesn't end it.
  await page.mouse.move(300, 600);
  await page.waitForTimeout(400);
  await expect(page.getByText("Listening…")).toBeVisible();
  await page.mouse.up();
  await expect.poll(() => page.evaluate(() => fake.pasted.length)).toBe(1);

  await keys.focus();
  await page.keyboard.down("Space");
  await expect(page.getByText("Listening…")).toBeVisible();
  await page.evaluate(() => fake.hear(0.1));
  await page.waitForTimeout(400);
  await page.keyboard.up("Space");
  await expect.poll(() => page.evaluate(() => fake.pasted.length)).toBe(2);
});

test("a new user gets through the first run without a mouse", async ({
  page,
  platform,
}) => {
  const typing = platform === "macos" ? "blocked" : "ready";
  await open(page, `?new&key=missing&microphone=ask&typing=${typing}`);
  await expect(heading(page)).toHaveText("Almost ready to talk.");
  await expect(page.getByLabel("OpenAI key")).toBeFocused();
  await page.keyboard.type("sk-disposable-example");
  await page.keyboard.press("Enter");
  await expect(page.getByText("Your OpenAI key works")).toBeVisible();

  await button(page, "Allow").focus();
  await page.keyboard.press("Enter");
  await expect(page.getByText("Microphone allowed")).toBeVisible();
  if (platform === "macos") {
    await expect(
      page.getByText(/^Add YapYap to the list that opens,/),
    ).toBeVisible();
    await button(page, "Open System Settings").focus();
    await page.keyboard.press("Enter");
    // Noticed without coming back to the window first.
    await page.evaluate(() => (fake.system.typing = "ready"));
    await expect(page.getByText("YapYap can type in other apps")).toBeVisible();
  }

  const box = page.getByLabel("Practice box");
  await expect(box).toBeFocused();
  await page.evaluate(() =>
    fake.refuse("capture_dictation_target", "insertion_self_focused"),
  );
  await page.keyboard.type("They said:");
  await say(page, "Hello there.");
  await expect(box).toHaveValue("They said: Hello there.");
  await expect(heading(page)).toHaveText("You're ready to talk.");
  await page.keyboard.press("ControlOrMeta+z");
  await expect(box).toHaveValue("They said:");

  await button(page, "Start using YapYap").focus();
  await page.keyboard.press("Enter");
  await expect(heading(page)).toHaveText(/^Hold/);
  // Not again the next time.
  await open(page, "?new");
  await expect(heading(page)).toHaveText(/^Hold/);
});

test("on macOS 27.3 the steps name the new setting", async ({
  page,
  platform,
}) => {
  test.skip(platform !== "macos");
  await open(page, "?new&typing=blocked&setting=override");
  await expect(
    page.getByText(
      /^Click \+, add YapYap, then choose Override System Protections\./,
    ),
  ).toBeVisible();
});

test("the window notices by itself when something was allowed", async ({
  page,
  platform,
}) => {
  const [what, say] =
    platform === "macos"
      ? ["typing", "YapYap can't type in other apps."]
      : ["microphone", "YapYap can't hear you."];
  await open(page, `?${what}=blocked`);
  await expect(heading(page)).toHaveText(say);
  await page.evaluate((name) => (fake.system[name] = "ready"), what);
  await expect(heading(page)).toHaveText(/^Hold/);
});

test("a key is checked, and never stays in the window", async ({ page }) => {
  await open(page, "?key=missing");
  const field = page.getByLabel("OpenAI key");
  const key = "sk-disposable-example-key";
  await page.evaluate(() =>
    fake.refuse("save_api_key", "validation_unauthorized"),
  );
  await field.fill(key);
  await button(page, "Save").click();
  await expect(page.getByRole("alert")).toHaveText(
    "OpenAI didn't accept that key.",
  );
  await expect(field).toHaveValue("");
  await expect(field).toBeFocused();

  await page.evaluate(() => {
    fake.answer("save_api_key", () => {
      fake.key = "saved";
      return "working";
    });
    fake.hold("save_api_key");
  });
  await field.fill(key);
  await page.keyboard.press("Enter");
  await expect(button(page, "Checking…")).toBeDisabled();
  await expect(field).toHaveValue("");
  await page.evaluate(() => fake.go.save_api_key());
  await expect(heading(page)).toHaveText(/^Hold/);
  const everywhere = await page.evaluate(
    () =>
      document.documentElement.outerHTML +
      JSON.stringify({ ...localStorage }) +
      JSON.stringify(fake.calls),
  );
  expect(everywhere).not.toContain(key);
});

test("words are never typed into the key field", async ({ page }) => {
  await open(page, "?key=missing");
  await page.evaluate(() => {
    fake.key = "saved";
    fake.refuse("capture_dictation_target", "insertion_self_focused");
  });
  await page.getByLabel("OpenAI key").fill("sk-disposable-example");
  await button(page, "Save").click();
  await button(page, "Settings").click();
  await button(page, "Replace").click();
  await expect(page.getByLabel("OpenAI key")).toBeFocused();
  await say(page, "Hello there.");
  await expect(page.getByLabel("OpenAI key")).toHaveValue("");
});

test("a kept recording can be heard, saved and finished with a new key", async ({
  page,
}) => {
  await open(page);
  await fail(page, "transcription_unauthorized", 2);
  await expect(heading(page)).toHaveText("OpenAI didn't accept your key.");

  await button(page, "Play recording").click();
  await expect(button(page, "Pause recording")).toBeVisible();
  await expect(page.locator(".wave .played").first()).toBeAttached();
  // The second it lasts is over.
  await expect(button(page, "Play recording")).toBeVisible();
  await button(page, "Save recording in Downloads").click();
  await expect(page.getByText("Saved in Downloads.")).toBeVisible();

  await page.evaluate(() =>
    fake.answer("transcribe_recording", () => "The words after all."),
  );
  await button(page, "Replace key").click();
  await expect(page.getByLabel("OpenAI key")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByLabel("OpenAI key")).toHaveCount(0);
  await button(page, "Replace key").click();
  await page.keyboard.type("sk-disposable-example");
  await button(page, "Save and finish").click();
  await expect(page.locator(".said p")).toHaveText("The words after all.");
  await expect(page.locator(".kept")).toHaveCount(0);
});

test("throwing a recording away asks first", async ({ page }) => {
  await open(page);
  await fail(page, "validation_network_failed", 2);
  await expect(heading(page)).toHaveText("YapYap can't reach OpenAI.");
  await button(page, "Discard recording").click();
  const sure = button(page, "Discard for good?");
  await expect(sure).toBeVisible();
  // Doing something else is a no.
  await button(page, "Settings").focus();
  await expect(sure).toHaveCount(0);
  await expect(page.locator(".kept")).toHaveCount(1);
  await button(page, "Discard recording").click();
  await sure.click();
  await expect(page.locator(".kept")).toHaveCount(0);
  await expect(heading(page)).toHaveText(/^Hold/);
});

test("words can be copied, unfolded and compared with what was said", async ({
  page,
}) => {
  await open(page);
  const long = "All of this was said in one go. ".repeat(20).trim();
  const original = `Draft, no wait, ${long}`;
  await say(page, original, { tidied: long });
  const words = page.locator(".said p");
  const folded = (await words.boundingBox()).height;
  await button(page, "Show all").click();
  expect((await words.boundingBox()).height).toBeGreaterThan(folded * 2);
  await button(page, "Show original").click();
  await expect(words).toHaveText(original);
  await button(page, "Copy").click();
  await expect(button(page, "Copied")).toBeVisible();
  expect(await page.evaluate(() => fake.copied)).toEqual([original]);
  await expect(button(page, "Copy")).toBeVisible();
});

test("Esc cancels even where another app has that key", async ({ page }) => {
  await open(page);
  await page.evaluate(() =>
    fake.taken.push("Escape", "Ctrl+Alt+Escape", "Alt+Escape"),
  );
  await talk(page);
  await page.waitForTimeout(400);
  await page.keyboard.press("Escape");
  await expect(page.getByText("Listening…")).toHaveCount(0);
  await release(page);
  await page.waitForTimeout(100);
  expect(await page.evaluate(() => fake.pasted)).toEqual([]);
  await expect(page.locator(".said")).toHaveCount(0);
});

test("a slow answer can be given up on without losing the recording", async ({
  page,
}) => {
  await page.clock.install();
  await open(page);
  await page.evaluate(() => {
    fake.hold("finish_live_stream");
    fake.hold("transcribe_recording");
    fake.press();
  });
  await page.clock.runFor(100);
  await page.evaluate(() => fake.hear(...Array(40).fill(0.1)));
  await page.clock.runFor(2000);
  await release(page);
  await page.clock.runFor(1200);
  expect(await page.evaluate(() => fake.overlay.text)).toBe("Still working…");
  await page.clock.runFor(12_000);
  await button(page, "Stop waiting").click();
  await page.clock.runFor(100);
  await expect(heading(page)).toHaveText("You stopped waiting.");
  await expect(button(page, "Try again")).toBeVisible();

  await button(page, "Try again").click();
  await page.clock.runFor(12_100);
  await button(page, "Stop waiting").click();
  await page.clock.runFor(100);
  await expect(heading(page)).toHaveText("You stopped waiting.");
  await expect(button(page, "Try again")).toBeVisible();
});

test("this is an app: nothing reloads it or leaves it", async ({ page }) => {
  await open(page);
  await page.evaluate(() => (window.here = true));
  for (const key of [
    "F5",
    "ControlOrMeta+r",
    "ControlOrMeta+Shift+r",
    "Alt+ArrowLeft",
  ])
    await page.keyboard.press(key);
  const menus = await page.evaluate(() => {
    const opens = (element) => {
      const event = new MouseEvent("contextmenu", {
        bubbles: true,
        cancelable: true,
      });
      return element.dispatchEvent(event);
    };
    return { page: opens(document.querySelector("h1")) };
  });
  expect(menus).toEqual({ page: false });
  expect(await page.evaluate(() => window.here)).toBe(true);
});

test("a ready update can be installed from the main window", async ({
  page,
}) => {
  await open(page);
  await page.evaluate(() =>
    fake.emit("update-status", { state: "ready", version: "0.4.0" }),
  );
  await expect(page.getByText("YapYap 0.4.0 is ready.")).toBeVisible();
  await button(page, "Restart to update").click();
  expect(await page.evaluate(() => fake.count("restart_to_update"))).toBe(1);
});
