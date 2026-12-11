import assert from "node:assert/strict";
import test from "node:test";
import { canCancel, projectSession } from "../src/sessionPresenter.ts";
// The shortcut is shown with the platform's key names (Control+Option on macOS).
import { formatShortcut } from "#platform";

function snapshot(patch = {}) {
  const base = {
    preferences: { shortcut: "Ctrl+Alt+F8", microphone: "", cleanup: true, fullAudio: true, live: true },
    readiness: {
      key: { state: "saved", busy: false },
      microphoneAccess: "ready",
      microphoneIssue: "",
      attemptedMicrophoneAccess: true,
      selectedMicrophone: "",
      escapeAvailable: true,
    },
    interaction: {
      held: false,
      heldAction: null,
      operationBusy: false,
      recordingShortcut: false,
      shortcutBusy: false,
      shortcutDraft: "Ctrl+Alt+F8",
      testMode: "record",
    },
    recovery: {
      captureInterruptionMessage: null,
      overlayCaptureReadySession: "",
      livePreviewSession: "",
      clipboardBackupAvailable: false,
    },
    active: false,
    canRestoreClipboard: false,
    dictationReady: true,
    shortcutAvailable: true,
    shortcutActive: "Ctrl+Alt+F8",
    dialogOpen: false,
    recordingPending: false,
    playbackPaused: true,
    recorder: { isRecording: false, hasRecording: false, hasPlayableRecording: false },
    session: {
      sessionId: "s1",
      state: "idle",
      busy: false,
      discarded: false,
      inserting: false,
      stalled: false,
      cleaning: false,
      transcript: "",
      cleanedTranscript: null,
      cleanupWarning: false,
      error: null,
      hasAudio: false,
      hasResult: false,
      usesFullAudio: true,
      usesCleanup: true,
      canRetryInsertion: false,
      targetIssue: null,
      insertion: null,
      insertionMessage: "",
      retainedCount: 0,
    },
    live: { state: "idle", text: "", error: null, hasGap: false, firstVisibleMs: null },
    timings: null,
  };
  return {
    ...base,
    ...patch,
    preferences: { ...base.preferences, ...patch.preferences },
    readiness: { ...base.readiness, ...patch.readiness },
    interaction: { ...base.interaction, ...patch.interaction },
    recovery: { ...base.recovery, ...patch.recovery },
    recorder: { ...base.recorder, ...patch.recorder },
    session: { ...base.session, ...patch.session },
    live: { ...base.live, ...patch.live },
  };
}

function text(patch, id) {
  return projectSession(snapshot(patch))[id].text;
}

test("a ready session says it is ready to dictate", () => {
  const view = projectSession(snapshot());
  assert.equal(view["dictation-status"].text, "Ready to dictate");
  assert.equal(view["home-panel"].state, "ready");
  assert.equal(view["setup-callout"].hidden, true);
  assert.equal(view["transcription-status"].text, "Hold your shortcut in any text field. Release to insert.");
  assert.equal(view["shortcut-display"].text, formatShortcut("Ctrl+Alt+F8"));
});

test("missing key keeps the setup sentence", () => {
  const view = projectSession(snapshot({
    dictationReady: false,
    readiness: { key: { state: "missing", busy: false }, microphoneAccess: "unknown" },
  }));
  assert.equal(view["dictation-status"].text, "Setup needed");
  assert.equal(view["home-panel"].state, "setup");
  assert.equal(view["setup-message"].text, "Add your OpenAI API key in Settings to start dictating.");
  assert.equal(view["setup-callout"].hidden, false);
});

test("holding the shortcut while recording says Listening", () => {
  const view = projectSession(snapshot({
    active: true,
    interaction: { held: true, heldAction: "record" },
    recorder: { isRecording: true },
    session: { state: "recording", sessionId: "s1" },
    recovery: { overlayCaptureReadySession: "s1" },
  }));
  assert.equal(view["dictation-status"].text, "Listening");
  assert.equal(view["home-panel"].state, "recording");
  assert.equal(view["hold-state"].text, "DOWN");
  assert.equal(view["transcription-status"].text, "Listening. Release to finish, or Esc to cancel.");
  assert.equal(canCancel(snapshot({
    interaction: { held: true },
    session: { state: "recording", hasResult: false },
    recordingPending: false,
  })), true);
});

test("a failed session without text asks for attention", () => {
  const view = projectSession(snapshot({
    session: { state: "failed", error: "transcription_network_failed" },
  }));
  assert.equal(view["dictation-status"].text, "Dictation needs attention");
  assert.equal(view["home-panel"].state, "error");
  assert.match(view["dictation-alert-text"].text, /Retry uses your saved recording|could not/);
  assert.equal(view["dictation-alert"].hidden, false);
});

test("an inserted session says Inserted", () => {
  const view = projectSession(snapshot({
    session: {
      state: "inserted",
      transcript: "hello",
      hasResult: true,
      insertion: { pasteAttempted: true, pasteSent: true, clipboardRestored: true, message: "Pasted." },
      insertionMessage: "Pasted.",
    },
  }));
  assert.equal(view["dictation-status"].text, "Inserted");
  assert.equal(view["transcription-status"].text, "Completed. Pasted. Your original words remain here until you discard them or quit.");
});

test("a clipboard that was not restored stays on the insertion message", () => {
  const message = "Paste may have landed. Clipboard restore failed.";
  const view = projectSession(snapshot({
    session: {
      state: "inserted",
      transcript: "hello",
      hasResult: true,
      insertion: { pasteAttempted: true, pasteSent: true, clipboardRestored: false, message },
      insertionMessage: message,
    },
  }));
  assert.equal(view["dictation-status"].text, "Text inserted · clipboard needs attention");
  assert.equal(view["home-panel"].state, "error");
  assert.match(view["dictation-alert-text"].text, /previous clipboard could not be restored/);
  assert.equal(view["transcription-status"].text, `Completed. ${message} Your original words remain here until you discard them or quit.`);
});

test("insertion text is copied from the snapshot and not rewritten", () => {
  const insertionMessage = "CODE-FROM-SNAPSHOT";
  assert.equal(
    text({
      session: {
        state: "failed",
        transcript: "hello",
        hasResult: true,
        canRetryInsertion: false,
        insertion: { pasteAttempted: true, pasteSent: false, clipboardRestored: true, message: insertionMessage },
        insertionMessage,
      },
    }, "transcription-status"),
    `${insertionMessage} Your original words remain here until you discard them or quit.`,
  );
});
