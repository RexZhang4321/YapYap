import { test, expect } from "@playwright/test";

test("Windows build keeps credential setup and shows no platform notice", async ({ page }) => {
  await ready(page);
  await expect(page.locator('.setup-callout:not(#setup-callout)')).toHaveCount(0);
  await expect(page.locator("#shortcut-display")).toHaveText("Ctrl+Alt+F8");
  await page.locator("#open-settings").click();
  await expect(page.locator("#api-key")).toBeEnabled();
  await expect(page.locator("#api-key-hint")).toContainText("Windows Credential Manager");
  expect((await snapshot(page)).commands).not.toContain("platform_info");
});

test("Mac build supports key setup and uses Mac labels", async ({ page }) => {
  await page.goto("http://localhost:1425/recovery-fixture.html");
  await expect(page.locator("#dictation-status")).toHaveText("Ready to dictate");
  await expect(page.locator('.setup-callout:not(#setup-callout)')).toHaveCount(0);
  await expect(page.locator("#shortcut-display")).toHaveText("Control+Option+F8");
  await expect(page.locator(".app-footer")).toContainText("menu bar");
  await page.locator("#open-settings").click();
  await expect(page.locator("#api-key")).toBeEnabled();
  await expect(page.locator("#api-key-hint")).toContainText("macOS Keychain");
  await expect(page.locator("#shortcut")).toHaveValue("Control+Option+F8");
  await page.locator("#shortcut-form").evaluate(form => form.requestSubmit());
  await expect(page.locator("#status")).toHaveText("Shortcut saved: Control+Option+F8");
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("com.jingxuan-zhang.yapyap/preferences")).shortcut)).toBe("Ctrl+Alt+F8");
  expect((await snapshot(page)).commands).toContain("has_api_key");
  expect((await snapshot(page)).commands).not.toContain("platform_info");
});

for (const port of [1424, 1425]) {
  test(`saving cannot claim readiness when the saved key is unreadable on ${port}`, async ({ page }) => {
    await page.goto(`http://localhost:${port}/recovery-fixture.html?key=blocked`);
    await expect(page.locator("#setup-message")).toContainText("could not be accessed");
    await page.locator("#open-settings").click();
    await page.locator("#api-key").fill("disposable-key-test-marker");
    await page.locator("#save-api-key").click();
    await expect(page.locator("#api-key-stored-status")).toHaveAttribute("data-state", "unknown");
    await expect(page.locator("#api-key-status")).toBeEmpty();
    await expect(page.locator("#api-key")).toHaveValue("");
    await expect(page.locator("#validate-api-key")).toBeDisabled();
  });
}

test("Mac can unlock its existing saved key and leave setup without reentering it", async ({ page }) => {
  await page.goto("http://localhost:1425/recovery-fixture.html?key=blocked");
  await expect(page.locator("#setup-message")).toContainText("could not be accessed");
  await page.locator("#open-settings").click();
  await expect(page.locator("#api-key-stored-status")).toContainText("Unlock saved key");
  await page.locator("#unlock-api-key").click();
  await expect(page.locator("#api-key-stored-status")).toHaveAttribute("data-state", "saved");
  await expect(page.locator("#unlock-api-key")).toHaveCount(0);
  await page.locator("#settings-close").click();
  await expect(page.locator("#dictation-status")).toHaveText("Ready to dictate");
  await expect(page.locator("#setup-callout")).toBeHidden();
  const commands = (await snapshot(page)).commands;
  expect(commands).toContain("unlock_api_key");
  expect(commands).not.toContain("save_api_key");
});

for (const port of [1424, 1425]) {
  test(`microphone-only mode captures without a key or provider calls on ${port}`, async ({ page }) => {
    await page.goto(`http://localhost:${port}/recovery-fixture.html?key=missing`);
    await expect(page.locator("#dictation-status")).toHaveText("Setup needed");
    await page.locator("#open-settings").click();
    await page.locator("#diagnostics").evaluate(element => { element.open = true; });
    await page.locator("#hotkey-action").selectOption("capture");
    await page.locator("#settings-close").click();
    await dictate(page);
    await expect(page.locator("#dictation-status")).toHaveText("Recording ready");
    await expect(page.locator("#transcribe-recording")).toBeHidden();
    const state = await snapshot(page);
    expect(state.session.audioRetained).toBe(true);
    expect(state.insertions).toHaveLength(0);
    await page.evaluate(() => {
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = (command, args) => {
        if (command === "download_recording") {
          window.__exportedRecording = Array.from(new Uint8Array(args));
          return Promise.resolve("/Downloads/recording.wav");
        }
        return invoke(command, args);
      };
    });
    await page.locator("#download-recording").click();
    await expect(page.locator("#download-recording-status")).toContainText("/Downloads/recording.wav");
    expect(await page.evaluate(() => window.__exportedRecording.slice(0, 4))).toEqual([82, 73, 70, 70]);
    expect((await snapshot(page)).session.audioRetained).toBe(true);
    for (const command of ["capture_dictation_target", "start_live_stream", "transcribe_recording", "cleanup_transcript"])
      expect(state.commands).not.toContain(command);
    const phases = await page.evaluate(() => window.__fixtureIPC.state.calls
      .filter(call => call.command === "update_overlay").map(call => call.args.snapshot.phase));
    expect(phases).toContain("recording");
    expect(phases.at(-1)).toBe("ready");
    await page.locator("#discard-transcription").click();
    await expect.poll(async () => (await snapshot(page)).session.audioRetained).toBe(false);
    await expect.poll(() => page.evaluate(() => window.__fixtureIPC.state.calls
      .filter(call => call.command === "update_overlay").at(-1)?.args.snapshot.phase)).toBe("hidden");
  });
}

test("cancel pending microphone access releases late capture without recording", async ({ page }) => {
  await page.goto("http://localhost:1425/recovery-fixture.html?key=missing");
  await expect(page.locator("#dictation-status")).toHaveText("Setup needed");
  await page.locator("#open-settings").click();
  await page.locator("#diagnostics").evaluate(element => { element.open = true; });
  await page.locator("#hotkey-action").selectOption("capture");
  await page.locator("#settings-close").click();
  await page.evaluate(() => {
    window.__fixtureIPC.holdMicrophone();
    window.__recoveryFixture.shortcut("Pressed");
  });
  await expect(page.locator("#dictation-status")).toHaveText("Opening microphone…");
  await page.locator("#cancel-dictation").click();
  await page.evaluate(() => {
    window.__lateMic();
    window.__recoveryFixture.shortcut("Released");
  });
  await expect.poll(() => page.evaluate(() => window.__fixtureIPC.state.lateReleased)).toBe(true);
  expect((await snapshot(page)).session.audioRetained).toBe(false);
  expect((await snapshot(page)).commands).not.toContain("start_live_stream");
});

for (const port of [1424, 1425]) {
  test(`cancelling after capture stops unlocks the next recording on ${port}`, async ({ page }) => {
    await page.goto(`http://localhost:${port}/recovery-fixture.html`);
    await expect(page.locator("#dictation-status")).toHaveText("Ready to dictate");
    await page.locator("#open-settings").click();
    await page.locator("#diagnostics").evaluate(element => { element.open = true; });
    await page.locator("#hotkey-action").selectOption("capture");
    await page.locator("#settings-close").click();
    await page.evaluate(() => {
      const { recorder } = window.__recoveryFixture;
      recorder.start = async () => { recorder.active = true; return "Fixture recording"; };
      recorder.stop = () => {
        recorder.active = false;
        const stopped = Promise.resolve({ samples: [new Float32Array(128)], sampleRate: 48000,
          channelCount: 1, frameCount: 128, deviceId: "fixture-mic", deviceLabel: "Fixture",
          durationSeconds: 128 / 48000 });
        // Cancel after capture has stopped, before its finalizer resumes.
        stopped.then(() => {
          const escape = window.__fixtureIPC.state.calls.findLast(call =>
            call.command === "plugin:global-shortcut|register" && call.args.shortcuts.includes("Escape"));
          escape.args.handler.onmessage({ shortcut: "Escape", state: "Pressed" });
        });
        return stopped;
      };
      window.__recoveryFixture.shortcut("Pressed");
    });
    await expect(page.locator("#dictation-status")).toHaveText("Listening");
    await expect.poll(() => page.evaluate(() => window.__fixtureIPC.state.calls.some(call =>
      call.command === "plugin:global-shortcut|register" && call.args.shortcuts.includes("Escape")))).toBe(true);
    await page.evaluate(() => window.__recoveryFixture.shortcut("Released"));
    await expect(page.locator("#dictation-status")).toHaveText("Ready to test microphone");
    expect((await snapshot(page)).session.audioRetained).toBe(false);
    await expect.poll(() => page.evaluate(() => window.__fixtureIPC.state.calls
      .filter(call => call.command === "update_overlay").at(-1)?.args.snapshot.phase)).toBe("hidden");
    await page.evaluate(() => window.__recoveryFixture.shortcut("Pressed"));
    await expect(page.locator("#dictation-status")).toHaveText("Listening");
    await page.locator("#cancel-dictation").click();
    await expect(page.locator("#dictation-status")).toHaveText("Ready to test microphone");
  });

  test(`Escape preserves Windows defaults and handles held Mac modifiers on ${port}`, async ({ page }) => {
    await page.goto(`http://localhost:${port}/recovery-fixture.html?key=missing`);
    await expect(page.locator("#dictation-status")).toHaveText("Setup needed");
    await page.locator("#open-settings").click();
    await page.locator("#prepare-microphone").click();
    await expect(page.locator("#microphone-access-help")).toContainText("Microphone ready");
    await page.locator("#diagnostics").evaluate(element => { element.open = true; });
    await page.locator("#hotkey-action").selectOption("capture");
    await page.locator("#settings-close").click();
    await page.evaluate(() => {
      window.__fixtureIPC.holdMicrophone();
      window.__recoveryFixture.shortcut("Pressed");
    });
    await expect(page.locator("#dictation-status")).toHaveText("Opening microphone…");
    const escape = port === 1425 ? "Ctrl+Alt+Escape" : "Escape";
    await expect.poll(() => page.evaluate(escape => window.__fixtureIPC.state.calls.some(call =>
      call.command === "plugin:global-shortcut|register" && call.args.shortcuts.includes(escape)), escape)).toBe(true);
    await page.evaluate(escape => {
      const binding = window.__fixtureIPC.state.calls.findLast(call =>
        call.command === "plugin:global-shortcut|register" && call.args.shortcuts.includes(escape));
      binding.args.handler.onmessage({ shortcut: escape, state: "Pressed" });
      window.__recoveryFixture.shortcut("Released");
      window.__lateMic();
    }, escape);
    await expect(page.locator("#dictation-status")).toHaveText("Ready to test microphone");
    await expect.poll(() => page.evaluate(() => window.__fixtureIPC.state.lateReleased)).toBe(true);
    await expect.poll(() => page.evaluate(escape => window.__fixtureIPC.state.calls.some(call =>
      call.command === "plugin:global-shortcut|unregister" && call.args.shortcuts.includes("Escape") &&
      call.args.shortcuts.includes(escape)), escape)).toBe(true);
    if (port === 1424) expect(await page.evaluate(() => window.__fixtureIPC.state.calls.some(call =>
      call.command === "plugin:global-shortcut|register" && call.args.shortcuts.includes("Ctrl+Alt+Escape")))).toBe(false);
    expect((await snapshot(page)).session.audioRetained).toBe(false);
    expect((await snapshot(page)).commands).not.toContain("start_live_stream");
    await expect.poll(() => page.evaluate(() => window.__fixtureIPC.state.calls
      .filter(call => call.command === "update_overlay").at(-1)?.args.snapshot.phase)).toBe("hidden");
  });
}

test("Windows keeps plain Escape independent of modified-Esc conflicts", async ({ page }) => {
  await ready(page);
  await page.locator("#open-settings").click();
  await page.locator("#diagnostics").evaluate(element => { element.open = true; });
  await page.locator("#hotkey-action").selectOption("capture");
  await page.locator("#settings-close").click();
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = (command, args) => {
      if (command === "plugin:global-shortcut|register" && args.shortcuts.includes("Ctrl+Alt+Escape"))
        return Promise.reject("shortcut_already_registered");
      return invoke(command, args);
    };
    window.__fixtureIPC.holdMicrophone();
    window.__recoveryFixture.shortcut("Pressed");
  });
  await expect(page.locator("#dictation-status")).toHaveText("Opening microphone…");
  await expect.poll(() => page.evaluate(() => window.__recoveryFixture.application.readiness.escapeAvailable)).toBe(true);
  await expect(page.locator("#cancel-hint")).toContainText("Press Esc");
  await page.evaluate(() => {
    const binding = window.__fixtureIPC.state.calls.findLast(call =>
      call.command === "plugin:global-shortcut|register" && call.args.shortcuts.includes("Escape"));
    binding.args.handler.onmessage({ shortcut: "Escape", state: "Pressed" });
    window.__recoveryFixture.shortcut("Released");
    window.__lateMic();
  });
  await expect(page.locator("#dictation-status")).toHaveText("Ready to test microphone");
});

for (const port of [1424, 1425]) {
  test(`cancel cannot start another dictation during a pending clipboard copy on ${port}`, async ({ page }) => {
    await page.goto(`http://localhost:${port}/recovery-fixture.html`);
    await expect(page.locator("#dictation-status")).toHaveText("Ready to dictate");
    await page.evaluate(async () => {
      await window.__recoveryFixture.startSuccessful();
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = (command, args) => command === "copy_dictation_text"
        ? new Promise(resolve => { window.__finishCopy = resolve; })
        : invoke(command, args);
    });
    await page.locator("#copy-transcript").click();
    await expect.poll(() => page.evaluate(() => typeof window.__finishCopy)).toBe("function");
    await page.locator("#cancel-dictation").click();
    expect(await page.evaluate(() => window.__recoveryFixture.application.interaction.operationBusy)).toBe(true);
    await page.evaluate(() => window.__recoveryFixture.shortcut("Pressed"));
    expect((await snapshot(page)).session.state).toBe("discarded");
    await page.evaluate(() => window.__finishCopy("Fixture copy complete"));
    await expect.poll(() => page.evaluate(() => window.__recoveryFixture.application.interaction.operationBusy)).toBe(false);
    await page.evaluate(() => {
      window.__fixtureIPC.holdMicrophone("__nextMic");
      window.__recoveryFixture.shortcut("Pressed");
    });
    await expect(page.locator("#dictation-status")).toHaveText("Opening microphone…");
    await page.locator("#cancel-dictation").click();
    await page.evaluate(() => window.__nextMic());
  });
}

const original =
  "Original words: send 42 to user_id\n你好 😀 https://example.test/a?q=2";
const provisional = "Provisional, possibly incomplete words 17 😀";
async function ready(page, query = "", port = 1424) {
  await page.goto(`http://localhost:${port}/recovery-fixture.html${query}`);
  await expect(page.locator("#dictation-status")).toHaveText(
    query ? "Setup needed" : "Ready to dictate",
  );
}
async function seed(page, name) {
  await page.evaluate((name) => window.__recoveryFixture[name](), name);
  await expect(page.locator("#recovery-panel")).toBeVisible();
}
async function snapshot(page) {
  return page.evaluate(() => window.__recoveryFixture.snapshot());
}

async function dictate(page, live = "immediate", cleanup = "immediate") {
  await page.evaluate(async ({ live, cleanup }) => {
    const { recorder } = window.__recoveryFixture;
    recorder.start = async () => {
      recorder.active = true;
      return "Fixture recording";
    };
    recorder.stop = async () => {
      recorder.active = false;
      return { samples: [new Float32Array(128)], sampleRate: 48000,
        channelCount: 1, frameCount: 128, deviceId: "fixture-mic", deviceLabel: "Fixture",
        durationSeconds: 128 / 48000 };
    };
    window.__fixtureIPC.state.cleanup = cleanup;
    window.__fixtureIPC.state.live = live;
    window.__recoveryFixture.shortcut("Pressed");
    await new Promise(resolve => setTimeout(resolve, 0));
    window.__recoveryFixture.shortcut("Released");
  }, { live, cleanup });
}

for (const port of [1424, 1425]) {
  for (const fullAudio of [true, false]) {
    for (const cleanup of [true, false]) {
    test(`main app controls skip selected requests: port ${port}, full audio ${fullAudio}, cleanup ${cleanup}`, async ({ page }) => {
      await ready(page, "", port);
      await page.locator("#open-settings").click();
      await page.locator("#live-enabled").uncheck();
      await page.locator("#settings-close").click();
      await page.locator("#full-audio-enabled").setChecked(fullAudio);
      await page.locator("#main-cleanup-enabled").setChecked(cleanup);
      await dictate(page);
      await expect(page.locator("#dictation-status")).toHaveText("Inserted");
      const state = await snapshot(page);
      expect(state.commands.filter(command => command === "transcribe_recording")).toHaveLength(Number(fullAudio));
      expect(state.commands.filter(command => command === "cleanup_transcript")).toHaveLength(Number(cleanup));
      expect(state.commands.filter(command => command === "start_live_stream")).toHaveLength(Number(!fullAudio));
      expect(state.session.transcript).toBe(fullAudio ? original : provisional);
      expect(state.insertions).toHaveLength(1);
      expect(state.insertions[0].text).toBe(cleanup
        ? "Send 42 to user_id.\n你好 😀 https://example.test/a?q=2"
        : fullAudio ? original : provisional);
      if (cleanup) {
        expect(await page.evaluate(() => window.__fixtureIPC.state.calls
          .find(call => call.command === "cleanup_transcript").args.text)).toBe(fullAudio ? original : provisional);
      }
      if (!fullAudio) await expect(page.locator("#timing-transcription")).toHaveText("Skipped");
      if (!cleanup) await expect(page.locator("#timing-cleanup")).toHaveText("Skipped");
    });
    }
  }
}

for (const port of [1424, 1425]) {
test(`main phase controls persist and synchronize with settings on ${port}`, async ({ page }) => {
  await ready(page, "", port);
  await page.locator("#full-audio-enabled").uncheck();
  await page.locator("#main-cleanup-enabled").uncheck();
  await page.reload();
  await expect(page.locator("#full-audio-enabled")).not.toBeChecked();
  await expect(page.locator("#main-cleanup-enabled")).not.toBeChecked();
  await page.locator("#open-settings").click();
  await expect(page.locator("#cleanup-enabled")).not.toBeChecked();
  await expect(page.locator("#live-enabled")).toBeChecked();
  await expect(page.locator("#live-enabled")).toBeDisabled();
  await expect(page.locator("#live-enabled-help")).toContainText("required");
  await page.locator("#cleanup-enabled").check();
  await page.locator("#settings-close").click();
  await expect(page.locator("#main-cleanup-enabled")).toBeChecked();
});
}

for (const port of [1424, 1425]) {
test(`live-only dictation retains recording and retries full audio on ${port}`, async ({ page }) => {
  await ready(page, "", port);
  await page.locator("#full-audio-enabled").uncheck();
  await page.locator("#main-cleanup-enabled").uncheck();
  await dictate(page, "pending");
  await expect(page.locator("#dictation-status")).toHaveText("Finishing live transcription…");
  await expect(page.locator("#full-audio-enabled")).toBeDisabled();
  await expect(page.locator("#main-cleanup-enabled")).toBeDisabled();
  await page.evaluate(() => window.__fixtureIPC.emitLive({ kind: "delta", itemId: "fixture-item", text: "Partial" }));
  expect((await snapshot(page)).insertions).toHaveLength(0);
  await page.evaluate(() => window.__fixtureIPC.emitLive({ kind: "error", code: "live_disconnected" }));
  await expect(page.locator("#dictation-alert-text")).toContainText("recording is kept");
  const failed = await snapshot(page);
  expect(failed.session.audioRetained).toBe(true);
  expect(failed.commands).not.toContain("transcribe_recording");
  expect(failed.insertions).toHaveLength(0);
  await page.locator("#transcribe-recording").click();
  await expect(page.locator("#dictation-status")).toHaveText("Inserted");
  expect((await snapshot(page)).commands.filter(command => command === "transcribe_recording")).toHaveLength(1);
});

test(`automatic mode uses completed live words and records its decision on ${port}`, async ({ page }) => {
  await ready(page, "", port);
  await page.locator("#full-audio-enabled").check();
  await page.locator("#main-cleanup-enabled").check();
  await expect(page.locator("#auto-decide-enabled")).toBeChecked();
  await dictate(page);
  await expect(page.locator("#dictation-status")).toHaveText("Inserted");
  const state = await snapshot(page);
  expect(state.commands).toContain("start_live_stream");
  expect(state.commands).not.toContain("transcribe_recording");
  expect(state.session.transcript).toBe(provisional);
  await expect(page.locator("#timing-transcription")).toHaveText("Skipped");
  await expect(page.locator("#timing-decision")).toContainText("used completed live words");
  await expect(page.locator("#timing-auto-summary")).toContainText("1 automatic dictation");
});

test(`cleanup failure inserts the original and retains it on ${port}`, async ({ page }) => {
  await ready(page, "", port);
  await page.locator("#full-audio-enabled").check();
  await page.locator("#main-cleanup-enabled").check();
  await page.locator("#auto-decide-enabled").uncheck();
  await dictate(page, "immediate", "error");
  await expect(page.locator("#dictation-status")).toHaveText("Inserted");
  const state = await snapshot(page);
  expect(state.commands.filter(command => command === "cleanup_transcript")).toHaveLength(1);
  expect(state.session.transcript).toBe(original);
  expect(state.session.cleanedTranscript).toBeNull();
  expect(state.insertions).toHaveLength(1);
  expect(state.insertions[0].text).toBe(original);
  await expect(page.locator("#cleanup-status")).toContainText("original words are used instead");
});

test(`destination capture refusal shows the native reason on ${port}`, async ({ page }) => {
  await ready(page, "", port);
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = (command, args) => command === "capture_dictation_target"
      ? Promise.reject("insertion_clipboard_restore_before_dictation")
      : invoke(command, args);
  });
  await dictate(page);
  await expect(page.locator("#dictation-alert-text")).toContainText(
    "could not be captured. Restore the previous clipboard before another dictation. Focus your intended text field");
  expect((await snapshot(page)).insertions).toHaveLength(0);
});

test(`event log excludes fixture transcripts and can be cleared on ${port}`, async ({ page }) => {
  await ready(page, "", port);
  await page.locator("#full-audio-enabled").check();
  await page.locator("#main-cleanup-enabled").check();
  await dictate(page);
  await expect(page.locator("#dictation-status")).toHaveText("Inserted");
  await page.locator("#open-settings").click();
  await page.getByText("Developer diagnostics", { exact: true }).click();
  const log = page.locator("#events");
  expect(await log.locator("li").count()).toBeGreaterThan(0);
  const events = await log.innerText();
  expect(events).not.toContain(original);
  expect(events).not.toContain(provisional);
  expect(events).not.toContain("Send 42 to user_id");
  await page.locator("#clear-log").click();
  await expect(log.locator("li")).toHaveCount(0);
});
}

test("dictation consumes application preferences even when presentation controls are changed directly", async ({ page }) => {
  await ready(page);
  await page.evaluate(async () => {
    const { ui } = await import("/src/ui/store.ts");
    const { application, recorder } = window.__recoveryFixture;
    application.setPreferences({ cleanup: false, live: false });
    application.updateReadiness({ selectedMicrophone: "chosen-input" });
    // Only an input event can request a settings change. Stale/tampered view
    // values must not alter the next session or its provider requests.
    ui.control("cleanup-enabled").checked = true;
    ui.control("live-enabled").checked = true;
    ui.control("microphone").value = "wrong-input";
    ui.control("hotkey-action").value = "live";
    recorder.start = async deviceId => {
      window.__chosenInput = deviceId;
      recorder.active = true;
      return "Fixture recording";
    };
    recorder.stop = async () => {
      recorder.active = false;
      return { samples: [new Float32Array(128)], sampleRate: 48000,
        channelCount: 1, frameCount: 128, deviceId: "chosen-input", deviceLabel: "Fixture",
        durationSeconds: 128 / 48000 };
    };
    window.__fixtureIPC.state.transcription = "immediate";
    window.__recoveryFixture.shortcut("Pressed");
    await Promise.resolve();
    window.__recoveryFixture.shortcut("Released");
  });
  await expect(page.locator("#dictation-status")).toHaveText("Inserted");
  const state = await snapshot(page);
  expect(state.commands.filter(command => command === "cleanup_transcript")).toHaveLength(0);
  expect(state.commands.filter(command => command === "start_live_stream")).toHaveLength(0);
  expect(state.insertions).toHaveLength(1);
  expect(state.insertions[0].text).toBe(original);
  expect(await page.evaluate(() => window.__chosenInput)).toBe("chosen-input");
  await page.locator("#open-settings").click();
  await expect(page.locator("#cleanup-enabled")).not.toBeChecked();
  await expect(page.locator("#live-enabled")).not.toBeChecked();
});

test("processing times update during requests, freeze on stop and clear on discard", async ({ page }) => {
  await ready(page);
  await expect(page.locator("#processing-timings")).toBeHidden();
  await seed(page, "startFinalStall");
  await expect(page.locator("#timing-transcription")).toContainText("running");
  await expect(page.locator("#timing-cleanup")).toHaveText("Skipped");
  const initial = await page.locator("#timing-transcription").textContent();
  await expect.poll(() => page.locator("#timing-transcription").textContent()).not.toBe(initial);
  await page.locator("#stop-waiting").click();
  await expect(page.locator("#timing-transcription")).toContainText("stopped");
  const frozen = await page.locator("#timing-transcription").textContent();
  await page.evaluate(() => window.__fixtureIPC.resolve("transcription", "Late response"));
  await expect(page.locator("#timing-transcription")).toHaveText(frozen);
  await page.locator("#discard-transcription").click();
  await expect(page.locator("#processing-timings")).toBeHidden();
});

test("completed timings remain visible and fit a narrow window", async ({ page }) => {
  await page.setViewportSize({ width: 380, height: 430 });
  await ready(page);
  await page.evaluate(() => window.__recoveryFixture.startSuccessful());
  await expect(page.locator("#processing-timings")).toBeVisible();
  for (const stage of ["preparation", "transcription", "cleanup", "destination", "insertion", "total"]) {
    await expect(page.locator(`#timing-${stage}`)).toHaveText(/^\d+\.\d{2} s$/);
  }
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test("insertion refusal explains the reason and shortcut retry pastes saved output at a newly captured target", async ({ page }) => {
  await ready(page);
  await page.evaluate(async () => {
    window.__fixtureIPC.state.insertion = { pasteAttempted: false, pasteSent: false,
      clipboardRestored: false, message: "insertion_caret_moved" };
    await window.__recoveryFixture.startSuccessful();
  });
  await expect(page.locator("#dictation-alert-text")).toContainText("Text cursor moved");
  await expect(page.locator("#dictation-alert-text")).toContainText("Focus your intended text field");
  await page.evaluate(() => {
    window.__fixtureIPC.state.insertion = undefined;
    window.__recoveryFixture.shortcut("Pressed");
    window.__recoveryFixture.shortcut("Pressed");
  });
  expect((await snapshot(page)).insertions).toHaveLength(1);
  await expect(page.locator("#dictation-status")).toHaveText("Release to paste saved text");
  await page.evaluate(() => {
    window.__recoveryFixture.shortcut("Released");
    window.__recoveryFixture.shortcut("Released");
  });
  await expect(page.locator("#dictation-status")).toHaveText("Inserted");
  await expect(page.locator("#dictation-alert")).toBeHidden();
  const state = await snapshot(page);
  expect(state.insertions).toHaveLength(2);
  expect(state.insertions[1]).toEqual(state.insertions[0]);
  expect(state.commands.filter(command => command === "capture_dictation_target")).toHaveLength(2);
  expect(state.commands.filter(command => command === "transcribe_recording")).toHaveLength(1);
  expect(state.commands.filter(command => command === "cleanup_transcript")).toHaveLength(1);
});

test("shortcut cannot repeat a paste with an uncertain outcome", async ({ page }) => {
  await ready(page);
  await page.evaluate(async () => {
    window.__fixtureIPC.state.insertion = { pasteAttempted: true, pasteSent: false,
      clipboardRestored: true, message: "insertion_paste_uncertain" };
    await window.__recoveryFixture.startSuccessful();
    window.__recoveryFixture.shortcut("Pressed");
    window.__recoveryFixture.shortcut("Released");
  });
  await expect(page.locator("#dictation-alert-text")).toContainText("paste outcome is uncertain");
  const state = await snapshot(page);
  expect(state.insertions).toHaveLength(1);
  expect(state.commands.filter(command => command === "capture_dictation_target")).toHaveLength(1);
  expect(state.session.transcript).toBe(original);
});

test("settings focus, controlled preferences, shortcut capture, and narrow layout", async ({
  page,
}) => {
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await ready(page);
  await expect(page.locator("#live-panel")).toBeHidden();
  await expect(page.locator("#recovery-panel")).toBeHidden();
  await page.locator("#open-settings").click();
  await expect(page.locator("#settings-close")).toBeFocused();
  await expect(page.locator("#diagnostics")).not.toHaveAttribute("open", "");
  await page.locator("#cleanup-enabled").uncheck();
  await page.locator("#live-enabled").uncheck();
  await page.locator("#shortcut-record").click();
  await expect(page.locator("#shortcut")).toHaveValue("Press your shortcut…");
  await page.keyboard.press("Escape");
  await expect(page.locator("#shortcut")).toHaveValue("Ctrl+Alt+F8");
  await page.locator("#shortcut-record").click();
  await page.keyboard.press("Control+Alt+KeyJ");
  await expect(page.locator("#shortcut")).toHaveValue("Ctrl+Alt+J");
  await page.locator("#settings-close").click();
  await page.reload();
  await expect(page.locator("#dictation-status")).toHaveText(
    "Ready to dictate",
  );
  await expect(page.locator("#shortcut-display")).toHaveText("Ctrl+Alt+J");
  await page.setViewportSize({ width: 380, height: 430 });
  await page.locator("#open-settings").click();
  await expect(page.locator("#cleanup-enabled")).not.toBeChecked();
  await expect(page.locator("#live-enabled")).not.toBeChecked();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  expect(
    await page
      .locator("#settings-dialog")
      .evaluate((element) => element.scrollWidth <= element.clientWidth),
  ).toBe(true);
  expect(errors).toEqual([]);
});

test("setup focuses the secret draft and clears it before saving", async ({
  page,
}) => {
  await ready(page, "?key=missing");
  await page.locator("#open-setup").click();
  await expect(page.locator("#api-key")).toBeFocused();
  await page.locator("#api-key").fill("disposable-privacy-test-marker");
  await expect(page.locator("#save-api-key")).toBeEnabled();
  const secretInState = await page.evaluate(async () => {
    const { ui } = await import("/src/ui/store.ts");
    return ui.snapshot("api-key").value;
  });
  expect(secretInState).toBe("");
  await page.locator("#save-api-key").click();
  await expect(page.locator("#api-key")).toHaveValue("");
  await expect(page.locator("#api-key-stored-status")).toHaveAttribute(
    "data-state",
    "saved",
  );
  await page.locator("#settings-close").click();
  await expect(page.locator("#dictation-status")).toHaveText(
    "Ready to dictate",
  );
});

test("rejecting a recovery dialog keeps processing and has no clipboard or paste effects", async ({
  page,
}) => {
  await ready(page);
  await seed(page, "startCleanupStall");
  await page.locator("#bypass-processing").click();
  await expect(page.locator("#recovery-confirm-text")).toHaveValue(original);
  await expect(page.locator("#recovery-confirm-cancel")).toBeFocused();
  await page.locator("#recovery-confirm-cancel").click();
  await expect(page.locator("#recovery-confirm-dialog")).not.toBeVisible();
  const state = await snapshot(page);
  expect(state.session.busy).toBe(true);
  expect(state.copies).toEqual([]);
  expect(state.insertions).toEqual([]);
});

test("confirming the exact original stops cleanup, copies once, and ignores a late result", async ({
  page,
}) => {
  await ready(page);
  await seed(page, "startCleanupStall");
  await page.locator("#open-settings").click();
  await expect(page.locator("#api-key")).toBeDisabled();
  await expect(page.locator("#remove-api-key")).toBeDisabled();
  await page.locator("#settings-close").click();
  await page.locator("#bypass-processing").click();
  await expect(page.locator("#recovery-confirm-text")).toHaveValue(original);
  await page.locator("#recovery-confirm-copy").click();
  await expect(page.locator("#copy-status")).toContainText(
    "Original transcript copied",
  );
  await page.evaluate(() =>
    window.__fixtureIPC.resolve("cleanup", "Late cleanup must be ignored"),
  );
  const state = await snapshot(page);
  expect(state.session.busy).toBe(false);
  expect(state.session.cleanedTranscript).toBeNull();
  expect(state.copies).toEqual([{ text: original, withoutBackup: false }]);
  expect(state.insertions).toEqual([]);
  await expect(page.locator("#transcript")).toHaveValue(original);
});

test("provisional recovery stays separate and keeps full audio for retry", async ({
  page,
}) => {
  await ready(page);
  await seed(page, "startFinalStall");
  await page.locator("#bypass-processing").click();
  await expect(page.locator("#recovery-confirm-text")).toHaveValue(provisional);
  await expect(page.locator("#recovery-confirm-warning")).toContainText(
    "not the final transcript",
  );
  await page.locator("#recovery-confirm-copy").click();
  await expect(page.locator("#provisional-copy-status")).toContainText(
    "Provisional live words copied",
  );
  const state = await snapshot(page);
  expect(state.session.transcript).toBe("");
  expect(state.session.audioRetained).toBe(true);
  expect(state.copies).toEqual([{ text: provisional, withoutBackup: false }]);
  expect(state.insertions).toEqual([]);
});

test("failed dictation discard returns to readiness and clears recovery", async ({
  page,
}) => {
  await ready(page);
  await seed(page, "startProviderError");
  await expect(page.locator("#dictation-status")).toHaveText(
    "Dictation needs attention",
  );
  await expect(page.locator("#transcribe-recording")).toBeEnabled();
  await page.locator("#discard-transcription").click();
  await expect(page.locator("#dictation-status")).toHaveText(
    "Ready to dictate",
  );
  await expect(page.locator("#recovery-panel")).toBeHidden();
  expect((await snapshot(page)).session.audioRetained).toBe(false);
});

for (const port of [1424, 1425]) {
test(`retained originals preserve rows and focus across dictations on ${port}`, async ({
  page,
}) => {
  await ready(page, "", port);
  await seed(page, "startSuccessful");
  await seed(page, "startSuccessful");
  const row = page.locator("#retained-results details").first();
  await row.locator("summary").click();
  await row.locator("textarea").focus();
  const sessionId = await row.getAttribute("data-session-id");
  await seed(page, "startSuccessful");
  const preserved = page.locator(`[data-session-id="${sessionId}"]`);
  await expect(preserved).toHaveAttribute("open", "");
  await expect(preserved.locator("textarea")).toBeFocused();
  await expect(preserved.locator("textarea")).toHaveValue(original);
  await expect(page.locator("#retained-results details")).toHaveCount(2);
  await preserved.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(page.locator("#retained-results details")).toHaveCount(1);
  await expect(page.locator("#retained-results summary")).toBeFocused();
});
}

test("overlay renders literal text, ignores stale revisions, scrolls to the tail, and clears on hide", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const callbacks = new Map();
    let sequence = 0,
      handler;
    window.__overlayFixture = {
      receive(snapshot) {
        callbacks.get(handler)?.({
          event: "overlay-state",
          id: 1,
          payload: snapshot,
        });
      },
    };
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) {
        const id = ++sequence;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id) {
        callbacks.delete(id);
      },
      invoke(command, args) {
        if (command === "plugin:event|listen") {
          handler = args.handler;
          return Promise.resolve(1);
        }
        if (
          command === "overlay_snapshot" &&
          location.search.includes("snapshot=failed")
        )
          return Promise.reject("fixture_snapshot_unavailable");
        if (command === "overlay_snapshot")
          return Promise.resolve({
            epoch: 1,
            revision: 0,
            phase: "hidden",
            text: "",
            preview: "off",
            hasGap: false,
            notice: "",
            pasteKey: "",
            escapeKey: false,
          });
        return Promise.resolve();
      },
    };
  });
  await page.goto("/overlay.html");
  await expect(page.locator("#overlay-title")).toHaveText("Ready to dictate");
  const text = "你好 😀 <img src=x onerror=alert(1)>\n".repeat(40);
  await page.evaluate(
    (text) =>
      window.__overlayFixture.receive({
        epoch: 1,
        revision: 2,
        phase: "recording",
        text,
        preview: "listening",
        hasGap: false,
        notice: "",
        pasteKey: "",
        escapeKey: false,
      }),
    text,
  );
  await expect(page.locator("#overlay-text")).toHaveText(text);
  await expect(page.locator("#overlay-text img")).toHaveCount(0);
  expect(
    await page
      .locator("#overlay-text")
      .evaluate(
        (element) =>
          element.scrollTop + element.clientHeight >= element.scrollHeight - 2,
      ),
  ).toBe(true);
  await page.evaluate(() =>
    window.__overlayFixture.receive({
      epoch: 1,
      revision: 1,
      phase: "error",
      text: "Stale",
      preview: "failed",
      hasGap: true,
      notice: "",
      pasteKey: "",
      escapeKey: false,
    }),
  );
  await expect(page.locator("#overlay")).toHaveAttribute(
    "data-phase",
    "recording",
  );
  await page.evaluate(() =>
    window.__overlayFixture.receive({
      epoch: 1,
      revision: 3,
      phase: "hidden",
      text: "",
      preview: "off",
      hasGap: false,
      notice: "",
      pasteKey: "",
      escapeKey: false,
    }),
  );
  await expect(page.locator("#overlay-text")).toHaveText("");
  await expect(page.locator("#overlay")).toHaveAttribute(
    "data-phase",
    "hidden",
  );
  await page.goto("/overlay.html?snapshot=failed");
  await expect(page.locator("#overlay-title")).toHaveText(
    "Open YapYap from the tray",
  );
  await page.evaluate(() =>
    window.__overlayFixture.receive({
      epoch: 1,
      revision: 1,
      phase: "recording",
      text: "Recovered preview",
      preview: "listening",
      hasGap: false,
      notice: "",
      pasteKey: "",
      escapeKey: false,
    }),
  );
  await expect(page.locator("#overlay-title")).toHaveText("Listening");
  await expect(page.locator("#overlay-text")).toHaveText("Recovered preview");
});

test.describe("overlay on a 1920x1080 screen", () => {
test.use({ viewport: { width: 440, height: 148 } });
test("overlay is see-through and grows to show a long message in full", async ({ page }) => {
  await page.addInitScript(() => {
    const callbacks = new Map();
    let sequence = 0, handler;
    window.__fits = [];
    // The overlay window is small; the monitor it sits on is not.
    Object.defineProperty(screen, "availWidth", { get: () => 1920 });
    Object.defineProperty(screen, "availHeight", { get: () => 1040 });
    window.__overlayFixture = {
      receive(snapshot) {
        callbacks.get(handler)?.({ event: "overlay-state", id: 1, payload: snapshot });
      },
    };
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) { const id = ++sequence; callbacks.set(id, callback); return id; },
      unregisterCallback(id) { callbacks.delete(id); },
      invoke(command, args) {
        if (command === "plugin:event|listen") { handler = args.handler; return Promise.resolve(1); }
        if (command === "fit_overlay") window.__fits.push(args);
        if (command === "overlay_snapshot")
          return Promise.resolve({ epoch: 1, revision: 0, phase: "hidden", text: "", preview: "off", hasGap: false, notice: "", pasteKey: "", escapeKey: false });
        return Promise.resolve();
      },
    };
  });
  await page.goto("/overlay.html");
  await expect(page.locator("#overlay-title")).toHaveText("Ready to dictate");
  const base = { epoch: 1, text: "", preview: "off", hasGap: false, notice: "", pasteKey: "", escapeKey: true };
  const background = await page.locator("#overlay").evaluate((element) => getComputedStyle(element).backgroundColor);
  const alpha = Number(/rgba\(.*,\s*([\d.]+)\)/.exec(background)?.[1] ?? 1);
  expect(alpha).toBeGreaterThan(0.5);
  expect(alpha).toBeLessThan(1);
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgba(0, 0, 0, 0)");

  const live = "word ".repeat(300);
  await page.evaluate((s) => window.__overlayFixture.receive(s), { ...base, revision: 1, phase: "recording", preview: "listening", text: live });
  await expect.poll(() => page.evaluate(() => window.__fits.length)).toBe(1);
  expect(await page.evaluate(() => window.__fits[0])).toEqual({ width: 440, height: 148 });

  const notice = "OpenAI rejected the request because the account has reached its usage limit for this billing period and needs a new payment method before it can continue transcribing.";
  await page.evaluate((s) => window.__overlayFixture.receive(s), { ...base, revision: 2, phase: "error", notice });
  await expect.poll(() => page.evaluate(() => window.__fits.length)).toBe(2);
  const { fit, screen } = await page.evaluate(() => ({ fit: window.__fits[1], screen: { width: window.screen.availWidth, height: window.screen.availHeight } }));
  expect(fit.width).toBeGreaterThan(440);
  expect(fit.width).toBeLessThanOrEqual(Math.floor(screen.width * 0.6));
  expect(fit.height).toBeLessThanOrEqual(Math.max(148, Math.floor(screen.height * 0.4)));
  // At the requested size the whole message shows without scrolling.
  await page.setViewportSize(fit);
  await expect(page.locator("#overlay-text")).toHaveText(notice);
  expect(await page.locator("#overlay-text").evaluate((element) => element.scrollHeight <= element.clientHeight + 1)).toBe(true);
});
});

test("vocabulary settings add and remove terms, and dictation applies personalization", async ({ page }) => {
  await ready(page);
  await dictate(page);
  await expect(page.locator("#transcript")).not.toHaveValue("");
  const commands = (await snapshot(page)).commands;
  expect(commands).toContain("capture_dictation_context");
  expect(commands).toContain("personalize_transcript");
  await expect(page.getByRole("button", { name: "Fix a word" })).toHaveCount(0);
  await page.locator("#open-settings").click();
  await page.locator("#vocabulary-input").fill("YapYap, Tauri");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  const vocabulary = page.getByRole("list", { name: "Your vocabulary" });
  await expect(vocabulary).toContainText("YapYap");
  await expect(vocabulary).toContainText("Tauri");
  await page.getByRole("button", { name: "Remove Tauri" }).click();
  await expect(vocabulary).not.toContainText("Tauri");
  const saved = await page.evaluate(() => window.__fixtureIPC.state.personalization);
  expect(saved.terms.map((t) => t.text)).toEqual(["YapYap"]);
});

test("a paste starts a correction watch, and a learned fix can be undone from the home screen", async ({ page }) => {
  await ready(page);
  await dictate(page);
  await expect.poll(async () => (await snapshot(page)).commands).toContain("watch_corrections");
  await page.evaluate(() => {
    const p = window.__fixtureIPC.state.personalization;
    p.terms.push({ text: "Tauri", learned: true, uses: 1 });
    p.corrections.push({ heard: "tari", meant: "Tauri", count: 1 });
    window.__fixtureIPC.emitEvent("personalization-learned", [{ heard: "tari", meant: "Tauri", rule: false }]);
  });
  const notice = page.getByRole("status", { name: "Learned words" });
  await expect(notice).toContainText("Learned “tari” → “Tauri” from your edit.");
  await page.locator("#open-settings").click();
  await expect(page.getByRole("list", { name: "Learned fixes" })).toContainText("seen once");
  await expect(page.getByRole("checkbox", { name: /Learn from words you correct/ })).toBeChecked();
  await page.locator("#settings-close").click();
  await notice.getByRole("button", { name: "Undo" }).click();
  await expect(notice).toContainText("Undone");
  const saved = await page.evaluate(() => window.__fixtureIPC.state.personalization);
  expect(saved.terms).toEqual([]);
  expect(saved.corrections).toEqual([]);
});
