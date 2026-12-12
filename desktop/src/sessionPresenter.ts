import type { Interaction, Preferences, Readiness, Recovery } from "./applicationModel.ts";
import {
  overlayNotice,
  overlayPhase,
  type OverlayLive,
  type OverlayPhase,
} from "./overlayState.ts";
import { selectProvisionalText } from "./provisionalRecovery.ts";
import type { InsertionResult, SessionState } from "./transcriptionSession.ts";
import { transcriptionError } from "./transcription.ts";
import { startupSummary, type LiveStartup } from "./liveTranscription.ts";
import type { ControlId, ControlState } from "./ui/store.ts";
import {
  credentialHint,
  formatShortcut,
  microphoneAccessHelp,
  microphoneSettingsHelp,
  supportsCredentialStorage,
} from "#platform";

export type ControlPatch = Partial<Record<ControlId, Partial<ControlState>>>;

export interface SessionSnapshot {
  preferences: Preferences;
  readiness: Readiness;
  interaction: Interaction;
  recovery: Recovery;
  active: boolean;
  canRestoreClipboard: boolean;
  dictationReady: boolean;
  shortcutAvailable: boolean;
  shortcutActive: string | null;
  dialogOpen: boolean;
  recordingPending: boolean;
  playbackPaused: boolean;
  recorder: {
    isRecording: boolean;
    hasRecording: boolean;
    hasPlayableRecording: boolean;
  };
  session: {
    sessionId: string;
    state: SessionState;
    busy: boolean;
    discarded: boolean;
    inserting: boolean;
    stalled: boolean;
    cleaning: boolean;
    transcript: string;
    cleanedTranscript: string | null;
    cleanupWarning: boolean;
    error: string | null;
    hasAudio: boolean;
    hasResult: boolean;
    usesFullAudio: boolean;
    usesCleanup: boolean;
    canRetryInsertion: boolean;
    targetIssue: string | null;
    insertion: InsertionResult | null;
    // Filled by the controller from the current insertion message. Codes replace
    // that string at the snapshot boundary; this presenter does not rewrite it.
    insertionMessage: string;
    retainedCount: number;
  };
  live: {
    state: "idle" | "connecting" | "listening" | "finishing" | "completed" | "failed" | "discarded";
    text: string;
    error: string | null;
    hasGap: boolean;
    firstVisibleMs: number | null;
    startup?: LiveStartup;
  };
  timings: { label: string; values: Record<string, string> } | null;
  // Local running tally of automatic decisions; durations and counts only.
  autoSummary: string;
}

export function applyPatch(
  ui: { control(id: ControlId): ControlState },
  patch: ControlPatch,
) {
  for (const id of Object.keys(patch) as ControlId[]) {
    const fields = patch[id];
    if (!fields) continue;
    const control = ui.control(id);
    for (const key of Object.keys(fields) as (keyof ControlState)[]) {
      const value = fields[key];
      if (value !== undefined) control[key] = value as never;
    }
  }
}

export function canCancel(snapshot: SessionSnapshot) {
  const session = snapshot.session;
  return (
    !session.discarded &&
    !session.inserting &&
    !snapshot.dialogOpen &&
    (session.state === "recording" ||
      session.busy ||
      snapshot.recordingPending ||
      session.state === "failed" ||
      session.hasResult)
  );
}

function provisional(snapshot: SessionSnapshot, allowProcessing = false) {
  const session = snapshot.session;
  return selectProvisionalText({
    sessionId: session.sessionId,
    previewSessionId: snapshot.recovery.livePreviewSession,
    sessionState: session.state,
    discarded: session.discarded,
    held: snapshot.interaction.held,
    operationBusy: snapshot.interaction.operationBusy,
    busy: session.busy,
    inserting: session.inserting,
    liveState: snapshot.live.state,
    text: snapshot.live.text,
    allowProcessing,
  });
}

function liveFailure(snapshot: SessionSnapshot) {
  return snapshot.recovery.livePreviewSession === snapshot.session.sessionId &&
    snapshot.live.state === "failed"
    ? snapshot.live.error
    : null;
}

function targetIssue(snapshot: SessionSnapshot) {
  return snapshot.session.error === "insertion_target_unavailable" &&
    snapshot.session.targetIssue
    ? ` ${snapshot.session.targetIssue}`
    : "";
}

// The one-line reason the overlay shows, so it can be acted on in place.
function overlayReason(snapshot: SessionSnapshot) {
  const session = snapshot.session;
  if (session.transcript && session.error === "insertion_target_unavailable")
    return `The destination could not be captured.${targetIssue(snapshot)}`;
  if (session.transcript && session.insertionMessage)
    return overlayNotice(session.insertionMessage);
  if (snapshot.recovery.captureInterruptionMessage)
    return overlayNotice(snapshot.recovery.captureInterruptionMessage);
  if (session.stalled) return "OpenAI is taking longer than expected.";
  if (session.error)
    return overlayNotice(transcriptionError(session.error, liveFailure(snapshot)));
  return liveFailure(snapshot) ?? "";
}

export function projectOverlay(snapshot: SessionSnapshot): {
  phase: OverlayPhase;
  live?: OverlayLive;
  actions: { notice: string; pasteKey: string; escapeKey: boolean };
} {
  const session = snapshot.session;
  const phase =
    session.sessionId !== snapshot.recovery.overlayCaptureReadySession
      ? "hidden"
      : overlayPhase({
          state: session.state,
          busy: session.busy,
          inserting: session.inserting,
          error: session.stalled ? "request_stalled" : session.error,
          insertion: session.insertion,
          interrupted:
            snapshot.recovery.captureInterruptionMessage !== null &&
            !session.transcript,
          stopping: snapshot.interaction.operationBusy && snapshot.recordingPending,
        });
  const showLive =
    snapshot.recovery.livePreviewSession === session.sessionId &&
    (snapshot.preferences.live || !session.usesFullAudio);
  return {
    phase,
    live: showLive ? snapshot.live : undefined,
    actions: {
      notice: overlayReason(snapshot),
      pasteKey:
        session.canRetryInsertion && snapshot.shortcutActive
          ? formatShortcut(snapshot.shortcutActive)
          : "",
      escapeKey: snapshot.readiness.escapeAvailable && canCancel(snapshot),
    },
  };
}

export function projectConfiguration(snapshot: SessionSnapshot): ControlPatch {
  return {
    shortcut: { value: formatShortcut(snapshot.interaction.shortcutDraft) },
    microphone: { value: snapshot.readiness.selectedMicrophone },
    "hotkey-action": { value: snapshot.interaction.testMode },
    "cleanup-enabled": { checked: snapshot.preferences.cleanup },
    "main-cleanup-enabled": { checked: snapshot.preferences.cleanup },
    "full-audio-enabled": { checked: snapshot.preferences.fullAudio },
    "auto-decide-enabled": { checked: snapshot.preferences.autoDecide },
    "live-enabled": {
      checked: snapshot.preferences.live || !snapshot.preferences.fullAudio,
    },
    "live-enabled-help": {
      text: snapshot.preferences.fullAudio
        ? "A preview while speaking. The final transcript may differ."
        : "Live transcription is required while full audio transcription is off.",
    },
  };
}

export function projectTimings(snapshot: SessionSnapshot): ControlPatch {
  if (!snapshot.timings) return { "processing-timings": { hidden: true } };
  const patch: ControlPatch = {
    "processing-timings": { hidden: false },
    "timing-auto-summary": { text: snapshot.autoSummary },
    "timing-total-label": { text: `${snapshot.timings.label} total` },
  };
  for (const stage of Object.keys(snapshot.timings.values)) {
    patch[`timing-${stage}` as ControlId] = {
      text: snapshot.timings.values[stage],
    };
  }
  return patch;
}

function projectLive(snapshot: SessionSnapshot): ControlPatch {
  const labels = {
    idle: "Live preview ready.",
    connecting: "Connecting live preview…",
    listening: "Receiving provisional words while you speak.",
    finishing: snapshot.session.usesFullAudio
      ? "Finishing live preview. Canonical transcription proceeds independently."
      : "Finishing live transcription for your final words.",
    completed: snapshot.session.usesFullAudio
      ? "Live preview complete; this text remains provisional."
      : "Live transcription complete. Full audio transcription is off.",
    failed: `${snapshot.live.error} Local capture and final transcription remain available.`,
    discarded: "Live preview cleared.",
  };
  const unavailable = provisional(snapshot) === null;
  return {
    "live-transcript": { value: snapshot.live.text },
    "live-latency": {
      text:
        snapshot.live.startup && Object.values(snapshot.live.startup).some((value) => value !== null)
          ? startupSummary(snapshot.live.startup)
          : snapshot.live.firstVisibleMs === null
            ? "First visible text: waiting"
            : `First visible text: ${Math.round(snapshot.live.firstVisibleMs)} ms after capture started`,
    },
    "live-status": {
      text:
        labels[snapshot.live.state] +
        (snapshot.live.hasGap
          ? " This preview contains a connection gap; final transcription uses the complete original audio."
          : ""),
    },
    "live-reconnect": {
      disabled: !snapshot.recorder.isRecording || snapshot.live.state !== "failed",
    },
    "copy-provisional": { disabled: unavailable },
    "copy-provisional-without-backup": { disabled: unavailable },
  };
}

export function projectHome(snapshot: SessionSnapshot): ControlPatch {
  const session = snapshot.session;
  const active = snapshot.active;
  const microphoneOnly = snapshot.interaction.testMode === "capture";
  const ready = microphoneOnly
    ? snapshot.readiness.microphoneAccess === "ready" && snapshot.shortcutAvailable
    : snapshot.dictationReady;
  const clipboardIssue =
    !!session.insertion?.pasteSent && !session.insertion.clipboardRestored;
  const needsAttention =
    session.state === "failed" || session.stalled || clipboardIssue;
  const cancellable = canCancel(snapshot);
  const patch: ControlPatch = {
    "home-panel": {
      state: needsAttention
        ? "error"
        : snapshot.interaction.held
          ? "recording"
          : active
            ? "active"
            : ready
              ? "ready"
              : "setup",
    },
    "shortcut-display": {
      text: snapshot.shortcutActive
        ? formatShortcut(snapshot.shortcutActive)
        : "Set a shortcut",
    },
    "setup-message": {
      text: microphoneOnly
        ? "Allow microphone access in Settings to test recording. No API key is needed."
        : !supportsCredentialStorage
          ? credentialHint
          : snapshot.readiness.key.state === "unknown" && !snapshot.readiness.key.busy
            ? "The saved key could not be accessed. Open Settings to restore access."
            : snapshot.readiness.key.state !== "saved"
              ? "Add your OpenAI API key in Settings to start dictating."
              : snapshot.readiness.microphoneAccess === "blocked"
                ? snapshot.readiness.microphoneIssue || microphoneSettingsHelp
                : snapshot.readiness.microphoneAccess === "unknown"
                  ? "Checking microphone access…"
                  : "Choose an available dictation shortcut in Settings.",
    },
    "microphone-access-help": {
      text:
        snapshot.readiness.microphoneAccess === "ready"
          ? "Microphone ready. It opens only while you dictate."
          : snapshot.readiness.microphoneAccess === "blocked"
            ? snapshot.readiness.microphoneIssue || "Allow microphone access, then retry."
            : microphoneAccessHelp,
    },
    "setup-callout": { hidden: ready || active },
    "live-panel": {
      hidden: !(
        (active &&
          (snapshot.preferences.live || !session.usesFullAudio) &&
          snapshot.live.text !== "") ||
        (session.state === "failed" && provisional(snapshot) !== null)
      ),
    },
    "recovery-panel": {
      hidden:
        snapshot.interaction.held ||
        (snapshot.interaction.operationBusy && !session.hasResult) ||
        (!session.hasResult && session.state !== "failed"),
    },
    "live-reconnect": {
      hidden: !snapshot.recorder.isRecording || snapshot.live.state !== "failed",
    },
    "cancel-hint": {
      hidden: !cancellable && (!ready || active),
      text: cancellable
        ? snapshot.readiness.escapeAvailable
          ? "Press Esc to cancel."
          : "Global Esc is unavailable. Use Cancel here."
        : "Press Esc while dictating to cancel.",
    },
    "audio-recovery": { hidden: !session.hasAudio },
    "current-result": { hidden: !session.transcript },
    "cleaned-transcript-panel": { hidden: session.cleanedTranscript === null },
    "provisional-recovery": {
      hidden: session.state !== "failed" || provisional(snapshot) === null,
    },
    "retained-panel": { hidden: session.retainedCount === 0 },
    "clipboard-recovery": { hidden: !snapshot.canRestoreClipboard },
    "dictation-status": {
      text: session.inserting
        ? "Inserting text…"
        : session.discarded &&
            (snapshot.interaction.operationBusy || session.busy)
          ? "Cancelled"
          : session.busy
            ? session.state === "failed" && session.transcript
              ? "Preparing to paste saved text…"
              : session.stalled
                ? session.cleaning
                  ? "Cleanup is taking longer than expected"
                  : "Transcription is taking longer than expected"
                : session.cleaning
                  ? "Tidying your words…"
                  : session.usesFullAudio
                    ? "Transcribing…"
                    : "Finishing live transcription…"
            : snapshot.interaction.held
              ? snapshot.interaction.heldAction === "retry"
                ? "Release to paste saved text"
                : snapshot.recorder.isRecording
                  ? "Listening"
                  : "Opening microphone…"
              : snapshot.interaction.operationBusy
                ? snapshot.readiness.microphoneAccess === "unknown"
                  ? "Checking microphone access…"
                  : "Finishing…"
                : clipboardIssue
                  ? "Text inserted · clipboard needs attention"
                  : session.state === "failed"
                    ? "Dictation needs attention"
                    : session.state === "inserted"
                      ? "Inserted"
                      : session.hasAudio
                        ? "Recording ready"
                        : ready
                          ? microphoneOnly
                            ? "Ready to test microphone"
                            : "Ready to dictate"
                          : "Setup needed",
    },
  };
  const detail =
    session.discarded && (snapshot.interaction.operationBusy || session.busy)
      ? "Stopping microphone capture. The pending transcription response will be ignored."
      : session.inserting
        ? "Please wait for the insertion result."
        : session.state === "failed"
          ? session.transcript
            ? "Check your destination, then copy or retry below."
            : session.hasAudio
              ? "Retry with your saved recording below."
              : "Check your microphone in Settings."
          : session.state === "inserted" && !ready
            ? "Finish setup in Settings before dictating again."
            : "";
  patch["dictation-detail"] = { text: detail, hidden: detail === "" };
  const message = clipboardIssue
    ? "Your text was sent to the destination, but the previous clipboard could not be restored. Check the destination before pasting again. Use Restore previous clipboard below, copy your text if needed, or Discard dictation to dismiss this alert."
    : session.inserting && session.stalled
      ? "The paste may already have been sent. It cannot be retracted. Waiting will end automatically; check the destination before copying or pasting again."
      : session.stalled
        ? session.cleaning
          ? "Cleanup is still waiting for OpenAI. Review and copy the original transcript below, stop waiting and keep your words, or cancel to discard this dictation. Cleanup falls back to the original after 30 seconds."
          : "Final transcription is still waiting for OpenAI. Stop waiting to keep the recording for retry, review and copy available live words, or cancel to discard this dictation. Live words may be incomplete and contain errors."
        : session.state === "failed"
          ? session.transcript
            ? session.error === "insertion_target_unavailable"
              ? `Your transcript is ready, but the destination could not be captured.${targetIssue(snapshot)} Focus your intended text field, then press and release your shortcut to paste the saved text there. You can also copy your text below or discard this dictation.`
              : session.canRetryInsertion
                ? `Text was not pasted. ${session.insertionMessage} Focus your intended text field, then press and release your shortcut to paste the saved text there. You can also copy your text below or discard this dictation.`
                : "The paste outcome is uncertain. Check the destination before pasting again. Copy your saved text below if needed, or discard this dictation."
            : snapshot.recovery.captureInterruptionMessage ||
              transcriptionError(
                session.error ?? "transcription_audio_invalid",
                liveFailure(snapshot),
              )
          : (snapshot.recovery.captureInterruptionMessage ?? "");
  patch["dictation-alert"] = { hidden: !message };
  patch["dictation-alert-text"] = { text: message };
  if (session.cleanedTranscript === null)
    patch["original-transcript-panel"] = { open: true };
  return patch;
}

function projectControls(snapshot: SessionSnapshot): ControlPatch {
  const session = snapshot.session;
  const locked = snapshot.active;
  const cancellable = canCancel(snapshot);
  const processingRecovery =
    session.busy &&
    !session.inserting &&
    !snapshot.interaction.held &&
    !snapshot.interaction.operationBusy;
  const recoverable = session.transcript || provisional(snapshot, true);
  let discardDisabled =
    session.inserting || session.state === "idle" || session.state === "discarded";
  if (snapshot.interaction.operationBusy && !snapshot.recordingPending)
    discardDisabled = true;
  let transcriptionStatus: string;
  if (session.discarded) {
    transcriptionStatus = session.busy
      ? "Cancelled. The pending response will be ignored."
      : "Dictation discarded.";
  } else if (session.inserting) {
    transcriptionStatus = "Inserting text. Please wait for the result.";
  } else if (session.busy) {
    transcriptionStatus =
      session.state === "failed" && session.transcript
        ? "Capturing your chosen paste destination…"
        : session.cleaning
          ? "Tidying your words…"
          : session.usesFullAudio
            ? "Transcribing…"
            : "Finishing live transcription…";
  } else if (session.state === "recording") {
    transcriptionStatus =
      snapshot.interaction.testMode === "live" ||
      snapshot.interaction.testMode === "capture"
        ? "Listening. Release to save this test recording."
        : "Listening. Release to finish, or Esc to cancel.";
  } else if (session.insertion) {
    transcriptionStatus =
      (session.state === "inserted" ? "Completed. " : "") +
      session.insertionMessage +
      (session.canRetryInsertion
        ? " Focus your intended text field, then press and release your shortcut to paste the saved text there. You can also copy the text."
        : " Your original words remain here until you discard them or quit.");
  } else if (session.transcript && session.error) {
    transcriptionStatus = session.canRetryInsertion
      ? `The destination could not be captured.${targetIssue(snapshot)} Focus your intended text field, then press and release your shortcut to paste the saved text there, or use Copy.`
      : "Check the destination before pasting again. Your text is safe here; use Copy if needed.";
  } else if (session.error) {
    transcriptionStatus =
      transcriptionError(session.error, liveFailure(snapshot)) +
      " Retry uses your saved recording." +
      (provisional(snapshot) !== null ? " Live words are also available below." : "");
  } else if (session.transcript) {
    transcriptionStatus =
      "Text ready. Your original words stay here until you discard them or quit.";
  } else {
    transcriptionStatus = session.hasAudio
      ? snapshot.interaction.testMode === "capture"
        ? "Recording saved in memory. Play it back, then discard or clear it. Nothing was uploaded."
        : "Recording saved. Choose Retry transcription to try again."
      : snapshot.interaction.testMode === "capture"
        ? "Hold your shortcut to test the microphone. Release to play back; nothing is uploaded."
        : snapshot.interaction.testMode === "live"
          ? "Hold your shortcut to preview live words."
          : "Hold your shortcut in any text field. Release to insert.";
  }
  return {
    "hold-state": { text: snapshot.interaction.held ? "DOWN" : "UP" },
    "restore-clipboard": { disabled: !snapshot.canRestoreClipboard },
    "live-enabled": { disabled: locked || !snapshot.preferences.fullAudio },
    "cleanup-enabled": { disabled: locked },
    "main-cleanup-enabled": { disabled: locked },
    "full-audio-enabled": { disabled: locked },
    "auto-decide-enabled": { disabled: locked },
    "apply-shortcut": {
      disabled:
        locked ||
        snapshot.interaction.shortcutBusy ||
        snapshot.interaction.recordingShortcut,
    },
    "shortcut-record": {
      disabled: locked || snapshot.interaction.shortcutBusy,
    },
    shortcut: { disabled: locked || snapshot.interaction.shortcutBusy },
    "hotkey-action": { disabled: locked },
    microphone: { disabled: locked },
    "refresh-devices": { disabled: locked },
    "prepare-microphone": {
      disabled: locked || snapshot.readiness.microphoneAccess === "ready",
      hidden: snapshot.readiness.microphoneAccess === "ready",
    },
    "play-recording": {
      disabled:
        locked || !snapshot.recorder.hasPlayableRecording || !snapshot.playbackPaused,
    },
    "stop-playback": { disabled: locked || snapshot.playbackPaused },
    "download-recording": { disabled: locked || !session.hasAudio },
    "clear-recording": { disabled: locked || !snapshot.recorder.hasRecording },
    "transcribe-recording": {
      disabled: locked || !session.hasAudio || !snapshot.playbackPaused,
      hidden: snapshot.interaction.testMode === "capture",
      text: snapshot.preferences.fullAudio
        ? "Retry transcription"
        : "Retry full audio transcription",
    },
    "discard-transcription": {
      disabled: discardDisabled,
      hidden:
        snapshot.interaction.held || session.busy || session.state === "recording",
      text: "Discard this dictation",
    },
    "cancel-dictation": {
      disabled: !cancellable,
      hidden: !cancellable,
      text:
        (session.busy || session.state === "recording" || snapshot.recordingPending
          ? "Cancel dictation"
          : "Discard dictation") +
        (snapshot.readiness.escapeAvailable ? " · Esc" : ""),
    },
    "processing-recovery": { hidden: !processingRecovery },
    "bypass-processing": {
      hidden: !processingRecovery || !recoverable,
      text: session.transcript
        ? "Skip cleanup · review original…"
        : "Use live words · review…",
    },
    "processing-recovery-hint": {
      text: session.transcript
        ? "You can stop cleanup and copy your original transcript for manual pasting."
        : session.usesFullAudio
          ? "Final transcription uses your full recording for accuracy. You can stop waiting and review the provisional live words, or keep the recording for retry."
          : "Waiting for the completed live words. You can stop waiting and review available words, or keep the recording for a full audio retry.",
    },
    "copy-transcript": {
      disabled: locked || !session.transcript,
      text: session.cleanedTranscript !== null ? "Copy cleaned" : "Copy transcript",
    },
    "copy-transcript-without-backup": {
      disabled: locked || !session.transcript,
      text: "Replace clipboard with text",
    },
    "copy-original": { disabled: locked || !session.transcript },
    "copy-original-without-backup": { disabled: locked || !session.transcript },
    "session-state": { text: session.state },
    "copy-text": { disabled: locked },
    "copy-without-backup": { disabled: locked },
    transcript: { value: session.transcript },
    "cleaned-transcript": { value: session.cleanedTranscript ?? "" },
    "cleanup-status": {
      text: session.cleanupWarning
        ? "Cleanup was unavailable. Your original words are used instead."
        : session.cleaning && !session.discarded
          ? "Tidying your words…"
          : session.cleanedTranscript !== null
            ? "Tidied text ready. Your original words are also available."
            : session.state !== "idle" && session.state !== "discarded"
              ? session.usesCleanup
                ? "Light cleanup is on."
                : "Using your original words."
              : snapshot.preferences.cleanup
                ? "Light cleanup is on for your next dictation."
                : "Your next dictation will use your original words.",
    },
    "transcription-status": { text: transcriptionStatus },
  };
}

function mergePatches(patches: ControlPatch[]): ControlPatch {
  const result: ControlPatch = {};
  for (const patch of patches) {
    for (const id of Object.keys(patch) as ControlId[]) {
      result[id] = { ...result[id], ...patch[id] };
    }
  }
  return result;
}

export function projectSession(snapshot: SessionSnapshot): ControlPatch {
  return mergePatches([
    projectTimings(snapshot),
    projectConfiguration(snapshot),
    projectLive(snapshot),
    projectControls(snapshot),
    projectHome(snapshot),
  ]);
}
