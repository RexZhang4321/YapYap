// Everything the main window asks of native code.
import { getVersion } from "@tauri-apps/api/app";
import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  register,
  type ShortcutEvent,
  unregister,
} from "@tauri-apps/plugin-global-shortcut";
import type { DictationServices } from "./dictations.ts";
import type { LiveEvent } from "./liveTranscription.ts";
import type { OverlaySnapshot } from "./overlayState.ts";
import type { Personalization } from "./personalization.ts";
import type { CaptureEvent, CaptureTransport } from "./recorder.ts";
import type { Checked, UpdateStatus } from "./updateStatus.ts";

/** Allowed, the system will ask, or only the user can change it in Settings. */
export type Access = "ready" | "ask" | "blocked";
export type Permission = "microphone" | "typing";
/**
 * The Mac setting that lets YapYap type in other apps. macOS 27.3 replaced the
 * Accessibility switch with "System & App Protection Override".
 */
export type TypingSetting = "accessibility" | "override";
export interface SystemStatus {
  microphone: Access;
  /** Also ready when the user chose only some apps. */
  typing: Access;
  /** Null on Windows, where nothing has to be allowed. */
  typingSetting: TypingSetting | null;
  /** Null where YapYap can't open at sign-in. */
  opensAtLogin: boolean | null;
}
export interface Microphones {
  default: string | null;
  names: string[];
}
export interface ScreenWordsReport {
  words: string[];
  charsRead: number;
  tookMs: number;
  reason: string | null;
}
export type Page = "openai-keys" | "openai-billing";

export interface Native {
  capture: CaptureTransport;
  dictation: DictationServices;
  hasKey(): Promise<boolean>;
  /** Saves a key unless OpenAI turns it down. */
  saveKey(key: string): Promise<"working" | "unchecked">;
  removeKey(): Promise<void>;
  checkKey(): Promise<void>;
  /** Lets the system ask the user for the saved key. */
  unlockKey(): Promise<boolean>;
  systemStatus(): Promise<SystemStatus>;
  requestAccess(kind: Permission): Promise<Access>;
  openPage(page: Page): Promise<void>;
  setOpenAtLogin(enabled: boolean): Promise<boolean>;
  microphones(): Promise<Microphones>;
  copy(text: string): Promise<void>;
  /** Saves a recording in Downloads and returns its path. */
  saveRecording(wav: Blob): Promise<string>;
  vocabulary(): Promise<Personalization>;
  saveVocabulary(data: Personalization): Promise<Personalization>;
  forgetLearned(heard: string, meant: string): Promise<Personalization>;
  /** Dev-build diagnostics for the last dictation's screen read; null in normal builds. */
  lastScreenWords(): Promise<ScreenWordsReport | null>;
  claimOverlay(): Promise<OverlaySnapshot>;
  updateOverlay(snapshot: OverlaySnapshot): Promise<void>;
  register(
    shortcut: string,
    handler: (pressed: boolean) => void,
  ): Promise<void>;
  unregister(shortcuts: string[]): Promise<void>;
  updateStatus(): Promise<UpdateStatus>;
  checkForUpdates(): Promise<Checked>;
  restartToUpdate(): Promise<void>;
  version(): Promise<string>;
  /** The first screen is drawn, so the window can appear. */
  ready(): Promise<void>;
  on<T>(event: string, handler: (payload: T) => void): Promise<() => void>;
}

function bytes(value: unknown): Uint8Array {
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (value instanceof Uint8Array) return value;
  return Array.isArray(value)
    ? Uint8Array.from(value as number[])
    : new Uint8Array();
}

async function raw(blob: Blob): Promise<Uint8Array> {
  return new Uint8Array(await blob.arrayBuffer());
}

export const native: Native = {
  capture: {
    start: (microphone, receive) =>
      invoke("start_native_capture", {
        deviceName: microphone || null,
        events: new Channel<CaptureEvent>(receive),
      }),
    stop: () => invoke("stop_native_capture"),
    pullLive: async (flush) =>
      bytes(await invoke("take_native_live_audio", { flush })),
    wav: async () => bytes(await invoke("native_capture_wav")),
    release: () => invoke("clear_native_capture"),
  },
  dictation: {
    live: {
      start: (streamId, receive, profile, engine, sessionId) =>
        invoke("start_live_stream", {
          streamId,
          events: new Channel<LiveEvent>(receive),
          profile,
          engine,
          sessionId: sessionId ?? null,
        }),
      append: (streamId, audio) =>
        invoke("append_live_audio", audio, {
          headers: { "x-live-stream": streamId },
        }),
      finish: (streamId) => invoke("finish_live_stream", { streamId }),
      cancel: (streamId) => invoke("cancel_live_stream", { streamId }),
      prewarm: (engines) => invoke("prewarm_live_stream", { engines }),
    },
    transcribe: (wav, profile, sessionId) =>
      invoke("transcribe_recording", wav, {
        headers: sessionId
          ? {
              "x-dictation-profile": profile,
              "x-dictation-session": sessionId,
            }
          : { "x-dictation-profile": profile },
      }),
    tidy: (text, profile) => invoke("cleanup_transcript", { text, profile }),
    async personalize(text) {
      try {
        const result = await invoke<unknown>("personalize_transcript", {
          text,
        });
        return typeof result === "string" && result.trim() ? result : text;
      } catch {
        return text;
      }
    },
    appProfile: () => invoke("capture_dictation_context"),
    readScreenWords: (sessionId) =>
      invoke("read_screen_words", { sessionId }),
    forgetScreenWords: (sessionId) =>
      invoke("forget_screen_words", { sessionId }),
    rememberPlace: (sessionId, again) =>
      invoke("capture_dictation_target", { sessionId, again }),
    forgetPlace: (sessionId) =>
      invoke("discard_dictation_target", { sessionId }),
    paste: (sessionId, text) =>
      invoke("insert_dictation_text", { sessionId, text }),
    watchCorrections: (text) => invoke("watch_corrections", { text }),
    setUnfinishedWork: (active) => invoke("set_unfinished_work", { active }),
  },
  hasKey: () => invoke("has_api_key"),
  saveKey: (key) => invoke("save_api_key", { key }),
  removeKey: () => invoke("delete_api_key"),
  checkKey: () => invoke("validate_api_key"),
  unlockKey: () => invoke("unlock_api_key"),
  systemStatus: () => invoke("system_status"),
  requestAccess: (kind) => invoke("request_access", { kind }),
  openPage: (page) => invoke("open_page", { page }),
  setOpenAtLogin: (enabled) => invoke("set_open_at_login", { enabled }),
  microphones: () => invoke("list_microphones"),
  copy: (text) => invoke("copy_text", { text }),
  saveRecording: async (wav) => invoke("download_recording", await raw(wav)),
  vocabulary: () => invoke("get_personalization"),
  saveVocabulary: (data) => invoke("save_personalization", { data }),
  forgetLearned: (heard, meant) => invoke("forget_learned", { heard, meant }),
  lastScreenWords: () => invoke("last_screen_words"),
  claimOverlay: () => invoke("claim_overlay"),
  updateOverlay: (snapshot) => invoke("update_overlay", { snapshot }),
  register: (shortcut, handler) =>
    register(shortcut, (event: ShortcutEvent) =>
      handler(event.state === "Pressed"),
    ),
  unregister: (shortcuts) => unregister(shortcuts),
  updateStatus: () => invoke("update_status"),
  checkForUpdates: () => invoke("check_for_updates"),
  restartToUpdate: () => invoke("restart_to_update"),
  version: getVersion,
  ready: () => invoke("main_ready"),
  on: (event, handler) =>
    listen(event, ({ payload }) => handler(payload as never)),
};
