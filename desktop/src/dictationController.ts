import { flushSync } from "react-dom";
import { ui } from "./ui/store";
import {
  register,
  unregister,
  type ShortcutEvent,
} from "@tauri-apps/plugin-global-shortcut";
import { invoke } from "@tauri-apps/api/core";
import {
  encodeWav,
  microphoneErrorMessage,
  PcmRecorder,
  type CapturedPcm,
} from "./audioCapture";
import {
  TranscriptionSession,
  type InsertionResult,
} from "./transcriptionSession";
import { insertionMessage, isInsertionCode } from "./insertion";
import { LiveTranscription, startupSummary } from "./liveTranscription";
import { nativeStreamingSTT } from "./liveTransport";
import {
  OverlayController,
  type OverlaySnapshot,
} from "./overlayState";
import { selectProvisionalText } from "./provisionalRecovery";
import {
  applyPatch,
  canCancel,
  projectConfiguration,
  projectHome,
  projectOverlay,
  projectSession,
  projectTimings,
  type SessionSnapshot,
} from "./sessionPresenter";
import { startShortcuts } from "./shortcutController";
import { confirmRecoveryCopy, type RecoveryCopyChoice } from "./recoveryCopy";
import { processingStages } from "./processingTimings";
import { cleanupReasonText } from "./autoDecision";
import {
  latencyLedgerKey,
  parseLedger,
  recordDictation,
  summarizeLedger,
} from "./latencyLedger";
import { NativePcmRecorder } from "./nativeCapture";

import { application as app } from "./applicationModel";
import { bindPreferences } from "./preferenceBinding";
import { personalize } from "./personalization";
import { openApp, nativeMicrophoneCapture, noMicrophone, pasteShortcut } from "#platform";

let initialized = false;

function shownInsertion(value: unknown): string {
  return typeof value === "string" ? insertionMessage(value) : String(value);
}
export function initializeDictation(ports: {
  playback: () => HTMLAudioElement;
  recoveryDialog: () => HTMLDialogElement;
}) {
  if (initialized) return;
  initialized = true;
  const cleanups: (() => void)[] = [];
  let latencyLedger = (() => {
    try {
      return parseLedger(localStorage.getItem(latencyLedgerKey));
    } catch {
      return parseLedger(null);
    }
  })();
  const onDocument = <K extends keyof DocumentEventMap>(
    type: K,
    listener: (event: DocumentEventMap[K]) => void,
    capture = false,
  ) => {
    document.addEventListener(type, listener, capture);
    cleanups.push(() => document.removeEventListener(type, listener, capture));
  };
  const insertionStatus = ui.control("insertion-status");
  const restoreButton = ui.control("restore-clipboard");
  const actionSelect = ui.control("hotkey-action");
  const microphoneSelect = ui.control("microphone");
  const inputLevelMeter = ui.control("input-level");
  const inputLevelStatus = ui.control("input-level-status");
  const recordingStatus = ui.control("recording-status");
  const recordingMetadata = ui.control("recording-metadata");
  const downloadRecordingButton = ui.control("download-recording");
  const clearRecordingButton = ui.control("clear-recording");
  const provisionalCopyStatus = ui.control("provisional-copy-status");
  const overlayStatus = ui.control("overlay-status");
  const dictationStatus = ui.control("dictation-status");
  const preferences = bindPreferences(ui, app, () => showState());
  const savePreferences = preferences.save;

  const shortcuts = startShortcuts({
    ui,
    app,
    register,
    unregister,
    onHold: (event) => onShortcut(event),
    canCancel: () => canCancelDictation(),
    cancel: () => cancelDictation(),
    refresh: () => showState(),
    showHome: () => showHomeState(),
    showDraft: () => showConfiguration(),
    save: savePreferences,
    log: (message) => log(message),
    occupied: () =>
      app.interaction.held ||
      app.interaction.operationBusy ||
      transcription.busy,
    listen: onDocument,
  });
  const shortcutBinding = shortcuts.shortcutBinding;
  const escapeBinding = shortcuts.escapeBinding;
  let insertionCapture: Promise<string> | null = null;
  let recordingStart: Promise<string> | null = null;
  let playbackUrl: string | null = null;
  const overlay = new OverlayController(
    () => invoke<OverlaySnapshot>("claim_overlay"),
    (snapshot) => invoke<void>("update_overlay", { snapshot }),
    (failed) => {
      overlayStatus.text = failed
        ? "The floating status window is unavailable. Recording and recovery remain available here."
        : `The floating window shows live words and status. ${openApp} to recover text.`;
    },
  );

  function log(message: string) {
    const line = new Date().toISOString() + "  " + message;
    ui.addLog(line);
    console.info(line);
  }

  function decisionText(): string {
    const decision = transcription.cleanupDecision;
    const source = transcription.transcriptSource;
    const notes: string[] = [];
    if (decision)
      notes.push(
        `${decision.run ? "cleanup ran" : "cleanup skipped"}: ${cleanupReasonText[decision.reason]}`,
      );
    if (transcription.decidesAutomatically && source === "live")
      notes.push("used completed live words");
    if (source === "full_audio_fallback")
      notes.push("live words incomplete, uploaded full audio");
    return notes.join(" · ");
  }

  function readSnapshot(): SessionSnapshot {
    const metrics = transcription.metrics;
    return {
      preferences: app.preferences,
      readiness: app.readiness,
      interaction: app.interaction,
      recovery: app.recovery,
      active: app.active,
      canRestoreClipboard: app.canRestoreClipboard,
      dictationReady: app.isReady(shortcutBinding.available),
      shortcutAvailable: shortcutBinding.available,
      shortcutActive: shortcutBinding.active,
      dialogOpen: ports.recoveryDialog().open,
      recordingPending: recordingStart !== null,
      playbackPaused: ports.playback().paused,
      recorder: {
        isRecording: recorder.isRecording,
        hasRecording: recorder.hasRecording,
        hasPlayableRecording: recorder.hasPlayableRecording,
      },
      session: {
        sessionId: transcription.sessionId,
        state: transcription.state,
        busy: transcription.busy,
        discarded: transcription.discarded,
        inserting: transcription.inserting,
        stalled: transcription.stalled,
        cleaning: transcription.cleaning,
        transcript: transcription.transcript,
        cleanedTranscript: transcription.cleanedTranscript,
        cleanupWarning: transcription.cleanupWarning !== null,
        error: transcription.error,
        hasAudio: transcription.audio !== null,
        hasResult: transcription.hasResult,
        usesFullAudio: transcription.usesFullAudio,
        usesCleanup: transcription.usesCleanup,
        canRetryInsertion: transcription.canRetryInsertion,
        targetIssue:
          transcription.targetIssue && isInsertionCode(transcription.targetIssue)
            ? insertionMessage(transcription.targetIssue)
            : null,
        insertion: transcription.insertion,
        insertionMessage: transcription.insertion?.message
          ? insertionMessage(transcription.insertion.message)
          : "",
        retainedCount: transcription.retainedResults.length,
      },
      live: {
        state: live.state,
        text: live.text,
        error: live.error,
        hasGap: live.hasGap,
        firstVisibleMs: live.firstVisibleMs,
        startup: { ...live.startup },
      },
      timings: metrics
        ? {
            label: metrics.label,
            values: Object.fromEntries(
              ([...processingStages, "total"] as const).map((stage) => [
                stage,
                stage === "decision" && decisionText()
                  ? `${metrics.display(stage)} · ${decisionText()}`
                  : metrics.display(stage),
              ]),
            ),
          }
        : null,
      autoSummary: summarizeLedger(latencyLedger),
    };
  }

  function recordLatency(sessionId: string) {
    const metrics = transcription.metrics;
    if (sessionId !== transcription.sessionId || !metrics || metrics.running) return;
    if (metrics.total.status !== "completed") return;
    latencyLedger = recordDictation(latencyLedger, {
      metrics,
      autoDecide: transcription.decidesAutomatically,
      cleanupDecision: transcription.cleanupDecision,
      transcriptSource: transcription.transcriptSource,
    });
    try {
      localStorage.setItem(latencyLedgerKey, JSON.stringify(latencyLedger));
    } catch { /* The tally is optional; dictation is unaffected. */ }
  }

  function setHidden(id: Parameters<typeof ui.control>[0], hidden: boolean) {
    ui.control(id).hidden = hidden;
  }

  function showConfiguration() {
    applyPatch(ui, projectConfiguration(readSnapshot()));
  }

  function showHomeState() {
    applyPatch(ui, projectHome(readSnapshot()));
  }

  function showTimings() {
    applyPatch(ui, projectTimings(readSnapshot()));
  }

  function showState() {
    const snapshot = readSnapshot();
    applyPatch(ui, projectSession(snapshot));
    const view = projectOverlay(snapshot);
    overlay.update(view.phase, view.live, view.actions);
    void escapeBinding.setActive(canCancel(snapshot));
    app.publish();
    showRetainedResults(snapshot.active);
  }

  function canCancelDictation() {
    return canCancel(readSnapshot());
  }

  function provisionalRecoveryText(allowProcessing = false): string | null {
    return selectProvisionalText({
      sessionId: transcription.sessionId,
      previewSessionId: app.recovery.livePreviewSession,
      sessionState: transcription.state,
      discarded: transcription.discarded,
      held: app.interaction.held,
      operationBusy: app.interaction.operationBusy,
      busy: transcription.busy,
      inserting: transcription.inserting,
      liveState: live.state,
      text: live.text,
      allowProcessing,
    });
  }

  function showRetainedResults(locked: boolean) {
    ui.setRetained(transcription.retainedResults, locked);
  }

  ui.onRetained((action, sessionId) => {
    const result = transcription.retainedResults.find(
      (result) => result.sessionId === sessionId,
    );
    if (
      !result ||
      app.interaction.held ||
      app.interaction.operationBusy ||
      transcription.busy
    )
      return;
    if (action === "discard") transcription.discardRetained(sessionId);
    else
      void copyRetained(
        action === "original" ? result.transcript : result.outputText,
        false,
      );
  });

  async function copyRetained(text: string, withoutBackup: boolean) {
    if (
      app.interaction.held ||
      app.interaction.operationBusy ||
      transcription.busy
    )
      return;
    app.updateInteraction({ operationBusy: true });
    showState();
    const resultStatus = ui.control("retained-copy-status");
    try {
      resultStatus.text = insertionMessage(
        await invoke<string>("copy_dictation_text", {
          text,
          withoutBackup,
        }),
      );
    } catch {
      resultStatus.text =
        "Copy failed. Restore the previous clipboard, or select and copy the original text above.";
    } finally {
      app.updateInteraction({ operationBusy: false });
      await refreshRestoreButton();
      showState();
    }
  }

  let loggedLiveFailure: string | null = null;
  let loggedStartup = false;
  function showLiveState() {
    const failure = live.state === "failed" ? live.errorCode : null;
    if (failure && failure !== loggedLiveFailure) log(`live preview failed: ${failure}`);
    loggedLiveFailure = failure;
    if (live.startup.firstWordsMs === null) loggedStartup = false;
    else if (!loggedStartup) {
      loggedStartup = true;
      log("live startup: " + startupSummary(live.startup));
    }
    showState();
  }

  // Keep one configured live connection ready while a key is saved and live
  // transcription is in use, so the hotkey skips connecting. No audio is sent.
  let prewarmWanted: boolean | null = null;
  function syncLivePrewarm() {
    const wanted =
      app.readiness.key.state === "saved" &&
      (app.preferences.live || !app.preferences.fullAudio);
    if (wanted === prewarmWanted) return;
    prewarmWanted = wanted;
    void nativeStreamingSTT.prewarm?.(wanted).catch(() => undefined);
  }
  cleanups.push(app.subscribe(syncLivePrewarm));

  const live = new LiveTranscription(nativeStreamingSTT, showLiveState);
  ui.on("hotkey-action", "change", () => {
    const mode = actionSelect.value;
    app.updateInteraction({
      testMode: mode === "live" || mode === "insert" || mode === "capture" ? mode : "record",
    });
    insertionStatus.text =
      app.interaction.testMode === "insert"
        ? "Ready. The target will be captured on key-down."
        : "Choose Text insertion test to check a destination.";
    showState();
  });
  ui.on("live-reconnect", "click", () => {
    if (recorder.isRecording) live.reconnect();
  });

  async function refreshRestoreButton() {
    try {
      app.updateRecovery({
        clipboardBackupAvailable: await invoke<boolean>("has_clipboard_backup"),
      });
    } catch {
      app.updateRecovery({ clipboardBackupAvailable: false });
    }
    restoreButton.disabled = !app.canRestoreClipboard;
    setHidden("clipboard-recovery", !app.canRestoreClipboard);
  }

  function displayRecording(recording: CapturedPcm) {
    if (transcription.discarded) {
      releaseRecording();
      return;
    }
    if (playbackUrl) URL.revokeObjectURL(playbackUrl);
    ui.control("download-recording-status").text = "";
    playbackUrl = null;

    const duration = recording.durationSeconds.toFixed(2);
    const device = recording.deviceLabel || "Unknown microphone";
    const captureDetails =
      recording.frameCount === 0
        ? ` · diagnostics: AudioContext ${recording.audioContextState}, AudioWorklet callbacks ${recording.workletProcessCalls}, input channels ${recording.workletInputChannels}, microphone track ${recording.trackState}${recording.trackMuted ? " (muted)" : ""}`
        : "";
    recordingMetadata.text = `Duration: ${duration} s · sample rate: ${recording.sampleRate.toLocaleString()} Hz · channels: ${recording.channelCount} · input: ${device} · PCM retained in memory${captureDetails}`;
    clearRecordingButton.disabled =
      app.interaction.operationBusy || app.interaction.held;

    const wav = recording.encodedWav
      ?? ((recording.samples[0]?.length ?? 0) > 0 ? encodeWav(recording) : null);
    if (recording.frameCount > 0 && wav) {
      // A microphone interruption may display the same stopped capture again.
      if (!transcription.hasResult) transcription.capture(wav);
      playbackUrl = URL.createObjectURL(wav);
      ports.playback().src = playbackUrl;
      ui.control("recording-playback").hidden = false;
      ports.playback().load();
      inputLevelStatus.text = "Audio samples received. Playback is ready.";
      recordingStatus.text =
        "Recording stopped. In-memory WAV playback is ready.";
    } else {
      transcription.failRecording();
      ports.playback().pause();
      ports.playback().removeAttribute("src");
      ports.playback().load();
      ui.control("recording-playback").hidden = true;
      recordingStatus.text = recording.frameCount > 0
        ? "The recording could not be prepared for playback."
        : `No audio frames were captured. AudioContext ${recording.audioContextState}; AudioWorklet callbacks ${recording.workletProcessCalls}; microphone input channels ${recording.workletInputChannels}; track ${recording.trackState}${recording.trackMuted ? " (muted)" : ""}.`;
      inputLevelStatus.text = "No audio samples received.";
    }
    showState();
  }

  const onCaptureStop = (recording: CapturedPcm, message: string) => {
    void live.finish();
    if (transcription.discarded) {
      releaseRecording();
      return;
    }
    app.updateRecovery({ captureInterruptionMessage: message });
    displayRecording(recording);
    recordingStatus.text = message;
    log("microphone disconnected; partial audio retained in memory");
  };
  const onCaptureError = (message: string) => {
    void live.finish();
    recordingStatus.text = `Microphone capture stopped: ${message}`;
    log("microphone capture stopped unexpectedly");
  };
  const onInputLevel = (rms: number) => {
    inputLevelMeter.value = String(Math.min(rms, 0.5));
    inputLevelStatus.text = `Input level: ${(rms * 100).toFixed(1)}% RMS`;
  };
  const recorder = nativeMicrophoneCapture
    ? new NativePcmRecorder(
        onCaptureStop,
        onCaptureError,
        onInputLevel,
        (bytes) => live.pushPcm16(bytes),
        undefined,
        (code) => live.noteLiveFailure(code),
      )
    : new PcmRecorder(onCaptureStop, onCaptureError, onInputLevel, (samples, sampleRate) =>
        live.push(samples, sampleRate),
      );

  const transcription = new TranscriptionSession(
    async (audio) =>
      personalize(invoke, await invoke<string>("transcribe_recording", audio)),
    () => {
      showState();
      void refreshRestoreButton();
    },
    releaseRecording,
    {
      capture: async (sessionId) => {
        try {
          await invoke<void>("capture_dictation_target", { sessionId });
        } finally {
          if (
            transcription.sessionId === sessionId &&
            !transcription.discarded
          ) {
            app.updateRecovery({ overlayCaptureReadySession: sessionId });
            showState();
          }
        }
      },
      insert: async (sessionId, text) => {
        const result = await invoke<InsertionResult>("insert_dictation_text", {
          sessionId,
          text,
        });
        // Watch the field briefly so YapYap can learn from the user's fixes.
        if (result?.pasteSent)
          void invoke("watch_corrections", { text }).catch(() => undefined);
        return result;
      },
      discard: (sessionId) =>
        invoke<void>("discard_dictation_target", { sessionId }),
    },
    { clean: (text) => invoke<string>("cleanup_transcript", { text }) },
  );

  app.connectSession(transcription, live);

  function releaseRecording() {
    // Recording cancellation stops the graph asynchronously before clearing it.
    if (recorder.isRecording || recorder.isStopping) return;
    ports.playback().pause();
    ports.playback().removeAttribute("src");
    ports.playback().load();
    ui.control("recording-playback").hidden = true;
    if (playbackUrl) URL.revokeObjectURL(playbackUrl);
    playbackUrl = null;
    recorder.clear();
    app.updateRecovery({ captureInterruptionMessage: null });
    inputLevelMeter.value = "0";
    inputLevelStatus.text = "Waiting for recording.";
    recordingMetadata.text = "No recording retained.";
    recordingStatus.text = "Audio released from memory.";
  }

  async function refreshMicrophones(reportEmptyList = true) {
    if (!navigator.mediaDevices?.enumerateDevices) {
      recordingStatus.text =
        "Microphone device listing is unavailable in this app environment.";
      return;
    }

    const previous =
      app.preferences.microphone || app.readiness.selectedMicrophone;
    const devices = (await navigator.mediaDevices.enumerateDevices()).filter(
      // WKWebView can return an anonymous device before microphone permission.
      // It cannot be selected by ID; the system-default option already covers it.
      (device) => device.kind === "audioinput" && device.deviceId !== "",
    );
    microphoneSelect.options = [
      { label: "System default microphone", value: "" },
      ...devices.map((device, index) => ({
        value: device.deviceId,
        label:
          device.label.trim() ||
          `Microphone ${index + 1} (label appears after access is granted)`,
      })),
    ];

    if (
      previous &&
      Array.from(microphoneSelect.options).some(
        (option) => option.value === previous,
      )
    ) {
      app.updateReadiness({ selectedMicrophone: previous });
    } else {
      app.updateReadiness({ selectedMicrophone: "" });
      if (previous)
        recordingStatus.text =
          "Your preferred microphone is disconnected. Using the system default until it returns.";
    }

    if (devices.length === 0 && reportEmptyList && !recorder.isRecording) {
      recordingStatus.text = noMicrophone;
    }
    showConfiguration();
  }

  async function prepareMicrophone() {
    if (!navigator.mediaDevices?.getUserMedia) {
      app.updateReadiness({
        attemptedMicrophoneAccess: true,
        microphoneAccess: "blocked",
      });
      app.updateReadiness({
        microphoneIssue:
          "Microphone capture is unavailable in this app environment.",
      });
      recordingStatus.text = app.readiness.microphoneIssue;
      showHomeState();
      return;
    }

    app.updateInteraction({ operationBusy: true });
    app.updateReadiness({ attemptedMicrophoneAccess: true });
    recordingStatus.text = "Requesting microphone access…";
    showState();

    let stream: MediaStream | null = null;
    try {
      await refreshMicrophones(false);
      const audio: MediaTrackConstraints = {
        channelCount: { ideal: 1 },
        echoCancellation: false,
        noiseSuppression: false,
        autoGainControl: false,
      };
      if (app.readiness.selectedMicrophone)
        audio.deviceId = { exact: app.readiness.selectedMicrophone };
      stream = await navigator.mediaDevices.getUserMedia({ audio });
      const track = stream.getAudioTracks()[0];
      if (!track)
        throw new Error("The selected input did not provide an audio track.");

      const label = track.label || "System default microphone";
      const sampleRate = track.getSettings().sampleRate;
      for (const mediaTrack of stream.getTracks()) mediaTrack.stop();
      stream = null;
      await refreshMicrophones(false);
      app.updateReadiness({ microphoneAccess: "ready", microphoneIssue: "" });
      recordingStatus.text = `Microphone ready: ${label}${sampleRate ? ` (${sampleRate.toLocaleString()} Hz)` : ""}.`;
      log("microphone permission prepared");
    } catch (error) {
      for (const track of stream?.getTracks() ?? []) track.stop();
      app.updateReadiness({ microphoneAccess: "blocked" });
      recordingError(error);
    } finally {
      app.updateInteraction({ operationBusy: false });
      showState();
    }
  }

  function recordingError(error: unknown) {
    const message = microphoneErrorMessage(error);
    recordingStatus.text = message;
    app.updateReadiness({
      microphoneIssue: message,
      microphoneAccess: "blocked",
    });
    log("microphone start failed: " + message);
  }

  async function finishRecording(
    started: Promise<string> | null,
    autoTranscribe = true,
  ) {
    const owner = app.nextOperation();
    const sessionId = transcription.sessionId;
    app.updateInteraction({ operationBusy: true });
    if (autoTranscribe) transcription.beginFinalization();
    showState();
    try {
      await started;
      if (owner !== app.operation || sessionId !== transcription.sessionId)
        return;
      const recording = await recorder.stop();
      if (owner !== app.operation || sessionId !== transcription.sessionId)
        return;
      recordingStart = null;
      if (transcription.discarded) {
        releaseRecording();
        return;
      }
      void live.finish();
      displayRecording(recording);
      if (app.recovery.captureInterruptionMessage)
        transcription.metrics?.finish("stopped");
      if (app.recovery.captureInterruptionMessage)
        recordingStatus.text = app.recovery.captureInterruptionMessage;
      void refreshMicrophones(false).catch(() => undefined);
      // Disconnected microphones retain partial capture for an explicit retry.
      if (!app.recovery.captureInterruptionMessage && autoTranscribe) {
        app.updateInteraction({ operationBusy: false });
        // Automatic mode prefers completed live words when the live stream
        // ran, and uploads the retained audio only if they are incomplete.
        const preferLive =
          transcription.usesFullAudio &&
          transcription.decidesAutomatically &&
          app.recovery.livePreviewSession === sessionId &&
          live.state !== "idle" &&
          live.state !== "failed" &&
          live.state !== "discarded";
        await transcription.transcribe(
          transcription.usesFullAudio && !preferLive
            ? undefined
            : () =>
                app.recovery.livePreviewSession === sessionId
                  ? live
                      .finishTranscript()
                      .then((text) => personalize(invoke, text))
                  : Promise.reject("transcription_live_unavailable"),
          preferLive,
        );
        recordLatency(sessionId);
      }
    } catch (error) {
      if (owner !== app.operation || sessionId !== transcription.sessionId)
        return;
      if (!recorder.isRecording) void live.finish();
      if (transcription.discarded) return;
      transcription.failRecording();
      // A startup handler already owns any permission/device failure.
      if (app.readiness.microphoneAccess !== "blocked") recordingError(error);
    } finally {
      if (owner === app.operation && sessionId === transcription.sessionId) {
        recordingStart = null;
        app.updateInteraction({ operationBusy: false });
        showState();
      }
    }
  }

  function runInsertion(pendingCapture: Promise<string> | null) {
    app.updateInteraction({ operationBusy: true });
    showState();
    void (async () => {
      try {
        if (!pendingCapture) throw new Error("No target capture was started.");
        await pendingCapture;
        insertionStatus.text = "Checking target and clipboard…";
        const result = await invoke<string>("insert_test_text");
        insertionStatus.text = insertionMessage(result);
        log(result);
      } catch (error) {
        insertionStatus.text = shownInsertion(error) + " Use Copy test text if needed.";
        log("insertion unavailable: " + String(error));
      } finally {
        app.updateInteraction({ operationBusy: false });
        await refreshRestoreButton();
        showState();
      }
    })();
  }

  function onShortcut(event: ShortcutEvent) {
    if (
      app.interaction.recordingShortcut ||
      app.interaction.shortcutBusy ||
      ports.recoveryDialog().open
    )
      return;
    if (event.state === "Pressed") {
      if (app.interaction.held) return;
      if (app.interaction.operationBusy || transcription.busy) {
        recordingStatus.text =
          "A session is still finalizing or stopping. Wait, or cancel and discard it before recording again.";
        return;
      }
      const requestedAction =
        app.interaction.testMode === "insert"
          ? "insert"
          : app.interaction.testMode === "capture"
            ? "capture"
          : app.interaction.testMode === "live"
            ? "live"
            : "record";
      if (requestedAction !== "insert" && transcription.canRetryInsertion) {
        app.updateInteraction({ held: true, heldAction: "retry" });
        showState();
        return;
      }
      if (
        requestedAction !== "insert" &&
        !transcription.canStart &&
        !transcription.canBeginNext
      ) {
        recordingStatus.text =
          "Recover or discard the unfinished dictation below before starting another.";
        showHomeState();
        return;
      }
      if (requestedAction !== "insert" && requestedAction !== "capture" && app.readiness.key.state !== "saved") {
        dictationStatus.text =
          "Add your OpenAI API key in Settings before dictating.";
        setHidden("setup-callout", false);
        return;
      }
      app.updateInteraction({ held: true, heldAction: requestedAction });
      showState();
      log(event.shortcut + " key-down");

      if (app.interaction.heldAction === "insert") {
        insertionCapture = invoke<string>("capture_target");
        void insertionCapture.catch(() => undefined);
        insertionStatus.text = "Capturing the focused target…";
        return;
      }

      app.nextOperation();
      // Record which kind of app will receive this dictation before the live
      // stream or upload reads it. Only a profile name comes back.
      if (app.interaction.heldAction !== "capture")
        void invoke<string>("capture_dictation_context")
          .then((profile) => log("app context: " + profile))
          .catch(() => undefined);
      transcription.begin(
        app.interaction.heldAction === "record",
        app.interaction.heldAction !== "capture" && app.preferences.cleanup,
        app.preferences.fullAudio,
        app.interaction.heldAction !== "capture" && app.preferences.autoDecide,
      );
      const sessionId = transcription.sessionId;
      ui.control("recovery-copy-status").text = "";
      provisionalCopyStatus.text = "";
      app.updateRecovery({ captureInterruptionMessage: null });
      if (app.interaction.heldAction === "live" || app.interaction.heldAction === "capture") {
        app.updateRecovery({
          overlayCaptureReadySession: transcription.sessionId,
        });
        showState();
      }
      app.updateRecovery({ livePreviewSession: transcription.sessionId });
      if (app.interaction.heldAction !== "capture" && (app.preferences.live || !app.preferences.fullAudio)) live.begin();
      else live.cancel();

      if (recorder.hasRecording) {
        recordingStatus.text =
          "Clear the previous recording before starting another.";
        recordingStart = Promise.reject(
          new Error("Clear the previous recording before starting another."),
        );
      } else {
        recordingStatus.text = "Requesting microphone access…";
        recordingStart = recorder
          .start(app.readiness.selectedMicrophone)
          .then(async (message) => {
            if (
              transcription.discarded ||
              transcription.sessionId !== sessionId
            )
              return message;
            app.updateReadiness({
              microphoneAccess: "ready",
              microphoneIssue: "",
            });
            live.captureStarted();
            recordingStatus.text = "Listening… " + message;
            log("microphone recording started");
            showState();
            void refreshMicrophones(false).catch(() => undefined);
            return message;
          })
          .catch((error: unknown) => {
            if (
              transcription.discarded ||
              transcription.sessionId !== sessionId
            )
              throw error;
            live.cancel();
            // No captured audio or text exists yet; a startup failure does not
            // create an unresolved result the user has to discard manually.
            transcription.discard();
            recordingError(error);
            showState();
            throw error;
          });
      }
      void recordingStart.catch(() => undefined);
    } else {
      if (!app.interaction.held) return;
      log(event.shortcut + " key-up");
      app.updateInteraction({ held: false });
      const action = app.interaction.heldAction;
      app.updateInteraction({ heldAction: null });
      showState();

      if (action === "insert") {
        const pendingCapture = insertionCapture;
        insertionCapture = null;
        runInsertion(pendingCapture);
      } else if (action === "record" || action === "live" || action === "capture") {
        recordingStatus.text = "Stopping recording…";
        finishRecording(recordingStart, action === "record");
      } else if (action === "retry") {
        void transcription.retryInsertion();
      }
    }
  }

  ui.on("clear-log", "click", () => {
    ui.clearLog();
  });

  ui.on("copy-text", "click", async () => {
    try {
      insertionStatus.text = insertionMessage(await invoke<string>("copy_test_text"));
    } catch (error) {
      insertionStatus.text = "Copy failed: " + shownInsertion(error);
    } finally {
      await refreshRestoreButton();
    }
  });

  ui.on("copy-without-backup", "click", async () => {
    try {
      insertionStatus.text = insertionMessage(
        await invoke<string>("copy_test_text_without_backup"),
      );
    } catch (error) {
      insertionStatus.text = "Copy failed: " + shownInsertion(error);
    } finally {
      await refreshRestoreButton();
    }
  });

  ui.on("restore-clipboard", "click", async () => {
    if (
      app.interaction.held ||
      app.interaction.operationBusy ||
      transcription.busy
    )
      return;
    app.updateInteraction({ operationBusy: true });
    showState();
    try {
      insertionStatus.text = insertionMessage(
        await invoke<string>("restore_previous_clipboard"),
      );
      if (transcription.insertion?.pasteSent)
        transcription.insertion.clipboardRestored = true;
    } catch (error) {
      insertionStatus.text = "Restore failed: " + shownInsertion(error);
    } finally {
      app.updateInteraction({ operationBusy: false });
      await refreshRestoreButton();
      showState();
    }
  });

  ui.on("refresh-devices", "click", () => {
    void refreshMicrophones().catch((error: unknown) => {
      recordingStatus.text = "Could not refresh microphones: " + String(error);
    });
  });

  ui.on("play-recording", "click", () => {
    void ports
      .playback()
      .play()
      .then(() => {
        recordingStatus.text = "Playing the captured recording.";
        showState();
      })
      .catch((error: unknown) => {
        recordingStatus.text = "Playback failed: " + String(error);
      });
  });

  ui.on("download-recording", "click", () => {
    const audio = transcription.audio;
    if (!audio) return;
    downloadRecordingButton.disabled = true;
    ui.control("download-recording-status").text = "Saving recording…";
    void audio.arrayBuffer()
      .then((bytes) => invoke<string>("download_recording", bytes))
      .then((path) => { ui.control("download-recording-status").text = `Saved recording to ${path}`; })
      .catch(() => { ui.control("download-recording-status").text = "Could not save the recording to Downloads."; })
      .finally(showState);
  });

  ui.on("stop-playback", "click", () => {
    ports.playback().pause();
    ports.playback().currentTime = 0;
    recordingStatus.text = "Playback stopped.";
    showState();
  });

  ui.on("recording-playback", "play", showState);
  ui.on("recording-playback", "pause", showState);
  ui.on("recording-playback", "ended", () => {
    recordingStatus.text = "Playback finished.";
    showState();
  });

  ui.on("prepare-microphone", "click", () => {
    void prepareMicrophone();
  });

  ui.on("clear-recording", "click", () => {
    if (
      app.interaction.held ||
      app.interaction.operationBusy ||
      transcription.busy
    )
      return;
    try {
      transcription.discard();
      provisionalCopyStatus.text = "";
      live.cancel();
      log("recording cleared from memory");
      showState();
    } catch (error) {
      recordingStatus.text = String(error);
    }
  });

  ui.on("transcribe-recording", "click", () => {
    if (
      app.interaction.testMode === "capture" ||
      app.interaction.held ||
      app.interaction.operationBusy ||
      !ports.playback().paused
    )
      return;
    void transcription.transcribe();
  });
  function cancelDictation() {
    if (transcription.inserting) return;
    const stoppingCapture =
      app.interaction.heldAction === "record" ||
      app.interaction.heldAction === "live" ||
      app.interaction.heldAction === "capture" ||
      recorder.isRecording ||
      recorder.isStopping;
    const started = recordingStart;
    const owner = app.nextOperation();
    app.updateInteraction({ held: false, heldAction: null });
    if (!transcription.discard()) return;
    recorder.cancelStartup();
    provisionalCopyStatus.text = "";
    live.cancel();
    if (stoppingCapture) {
      // A cancelled permission prompt may never resolve. It owns no active graph
      // and its eventual stream is disposed by the recorder's generation guard.
      const needsDrain = recorder.isRecording || recorder.isStopping;
      const stopping = needsDrain ? recorder.stop() : Promise.resolve(null);
      recordingStart = null;
      app.updateInteraction({ operationBusy: needsDrain });
      showState();
      void (async () => {
        try {
          await stopping;
        } catch {
          /* Nothing usable remains after explicit discard. */
        } finally {
          if (owner === app.operation) {
            releaseRecording();
            recordingStart = null;
            app.updateInteraction({ operationBusy: false });
            showState();
          }
        }
      })();
    } else if (started !== null) {
      // Capture may already have stopped while its finalizer still owns busy.
      // Cancellation invalidated that owner, so it cannot unlock the UI later.
      recordingStart = null;
      app.updateInteraction({ operationBusy: false });
    }
    void started?.catch(() => undefined);
    showState();
  }
  ui.on("discard-transcription", "click", cancelDictation);
  ui.on("cancel-dictation", "click", () => {
    if (canCancelDictation()) cancelDictation();
  });

  function stopProcessing() {
    if (!transcription.stopWaiting()) return false;
    app.nextOperation();
    recordingStart = null;
    app.updateInteraction({ operationBusy: false });
    showState();
    return true;
  }
  ui.on("stop-waiting", "click", stopProcessing);

  function confirmAvailableText(choice: RecoveryCopyChoice): Promise<boolean> {
    if (ports.recoveryDialog().open) return Promise.resolve(false);
    const original = choice.source === "original";
    ui.control("recovery-confirm-label").text = original
      ? "Original transcript · cleanup skipped"
      : "Provisional live words · final transcription skipped";
    ui.control("recovery-confirm-warning").text = original
      ? "Use the original transcript without cleanup? It may have unpolished punctuation and spoken fillers. Confirming stops waiting for cleanup and copies these words."
      : "Use these provisional live words? They may be incomplete, contain gaps or recognition errors, and have not been verified against the full recording. They are not the final transcript. Confirming copies these words for manual pasting.";
    if (choice.stopWaiting && !original)
      ui.control("recovery-confirm-warning").text +=
        " It also stops waiting for final transcription; your recording stays available for retry.";
    ui.control("recovery-confirm-text").value = choice.text;
    ui.control("recovery-confirm-cancel").text = choice.stopWaiting
      ? "Keep waiting"
      : "Cancel";
    ports.recoveryDialog().returnValue = "cancel";
    return new Promise((resolve) => {
      ports.recoveryDialog().addEventListener(
        "close",
        () => {
          resolve(ports.recoveryDialog().returnValue === "copy");
          showState();
        },
        { once: true },
      );
      flushSync(() => ui.flush());
      ports.recoveryDialog().showModal();
      showState();
      ui.focus("recovery-confirm-cancel");
    });
  }

  async function copyRecoveryChoice(
    choice: RecoveryCopyChoice,
    withoutBackup = false,
  ) {
    const resultStatus = ui.control("recovery-copy-status");
    let accepted = false;
    try {
      const copied = await confirmRecoveryCopy(choice, {
        confirm: async (snapshot) => {
          accepted = await confirmAvailableText(snapshot);
          return accepted;
        },
        isCurrent: (snapshot) =>
          snapshot.sessionId === transcription.sessionId &&
          !transcription.discarded &&
          !transcription.inserting &&
          (!snapshot.stopWaiting || transcription.busy),
        stopWaiting: stopProcessing,
        copy: async (text) => {
          app.updateInteraction({ operationBusy: true });
          showState();
          try {
            await invoke<string>("copy_dictation_text", {
              text,
              withoutBackup,
            });
            resultStatus.text = `${choice.source === "original" ? "Original transcript" : "Provisional live words"} copied. Return to your intended text field and press ${pasteShortcut}. Review the words before pasting.`;
            provisionalCopyStatus.text = resultStatus.text;
            ui.control("copy-status").text = resultStatus.text;
          } finally {
            app.updateInteraction({ operationBusy: false });
            await refreshRestoreButton();
            showState();
          }
        },
      });
      if (!copied && accepted) {
        const message =
          "Processing finished or the dictation changed while you reviewed these words. Nothing was copied. Review the current result and check your destination before copying again.";
        ui.control("copy-status").text = message;
        provisionalCopyStatus.text = message;
      }
    } catch {
      resultStatus.text =
        "Copy failed. Your words remain available. Select and copy them, or use Clipboard options to replace the clipboard.";
      provisionalCopyStatus.text = resultStatus.text;
    }
  }
  ui.on("bypass-processing", "click", () => {
    if (
      !transcription.busy ||
      transcription.inserting ||
      app.interaction.held ||
      app.interaction.operationBusy
    )
      return;
    const text = transcription.transcript || provisionalRecoveryText(true);
    if (text)
      void copyRecoveryChoice({
        sessionId: transcription.sessionId,
        text,
        source: transcription.transcript ? "original" : "provisional",
        stopWaiting: true,
      });
  });

  async function copySessionText(
    withoutBackup: boolean,
    source: "output" | "original" | "provisional",
  ) {
    if (
      app.interaction.held ||
      app.interaction.operationBusy ||
      transcription.busy ||
      transcription.inserting
    )
      return;
    const text =
      source === "provisional"
        ? provisionalRecoveryText()
        : source === "original"
          ? transcription.transcript
          : transcription.outputText;
    if (!text) return;
    if (source === "provisional") {
      await copyRecoveryChoice(
        {
          sessionId: transcription.sessionId,
          text,
          source: "provisional",
          stopWaiting: false,
        },
        withoutBackup,
      );
      return;
    }
    const resultStatus = ui.control("copy-status");
    app.updateInteraction({ operationBusy: true });
    showState();
    try {
      const result = await invoke<string>("copy_dictation_text", {
        text,
        withoutBackup,
      });
      resultStatus.text =
        insertionMessage(result) +
        ` Return to your intended text field and press ${pasteShortcut} to paste.`;
    } catch {
      resultStatus.text =
        "Copy failed. Restore the previous clipboard, or open Clipboard options and choose Replace clipboard if you want to replace its contents.";
    } finally {
      app.updateInteraction({ operationBusy: false });
      await refreshRestoreButton();
      showState();
    }
  }
  ui.on("copy-transcript", "click", () => {
    void copySessionText(false, "output");
  });
  ui.on("copy-transcript-without-backup", "click", () => {
    void copySessionText(true, "output");
  });
  ui.on("copy-original", "click", () => {
    void copySessionText(false, "original");
  });
  ui.on("copy-original-without-backup", "click", () => {
    void copySessionText(true, "original");
  });
  ui.on("copy-provisional", "click", () => {
    void copySessionText(false, "provisional");
  });
  ui.on("copy-provisional-without-backup", "click", () => {
    void copySessionText(true, "provisional");
  });

  const onDeviceChange = () => {
    void refreshMicrophones(false).catch(() => undefined);
  };
  navigator.mediaDevices?.addEventListener?.("devicechange", onDeviceChange);
  cleanups.push(() =>
    navigator.mediaDevices?.removeEventListener?.(
      "devicechange",
      onDeviceChange,
    ),
  );

  cleanups.push(
    app.onKeyState(() => {
      if (
        app.readiness.key.state === "saved" &&
        !app.readiness.attemptedMicrophoneAccess &&
        !app.interaction.held &&
        !app.interaction.operationBusy &&
        !transcription.busy
      )
        void prepareMicrophone();
      showHomeState();
    }),
  );

  const timingRefresh = setInterval(() => {
    if (transcription.metrics?.running) showTimings();
  }, 250);
  cleanups.push(() => clearInterval(timingRefresh));

  showState();
  syncLivePrewarm();
  void refreshRestoreButton();
  void refreshMicrophones().catch((error: unknown) => {
    recordingStatus.text = "Could not list microphones: " + String(error);
  });
  void shortcuts.applyInitial(app.interaction.shortcutDraft);

  // Fixture hook insertion point
  const dispose = () => {
    for (const cleanup of cleanups) cleanup();
    shortcuts.dispose();
    live.cancel();
    recorder.cancelStartup();
    void recorder
      .stop()
      .catch(() => undefined)
      .finally(() => {
        ports.playback().pause();
        if (playbackUrl) URL.revokeObjectURL(playbackUrl);
      });
  };
  window.addEventListener("pagehide", dispose, { once: true });
}
