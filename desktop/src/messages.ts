// The sentences for native result codes. Codes never reach the user, and an
// unknown one gets the general sentence.
import { isKeyProblem } from "./dictation.ts";
import type { TypingSetting } from "./native.ts";
import type { Tone } from "./overlayState.ts";

/** Something short the overlay says. */
export interface Notice {
  text: string;
  /** A second line saying what to do. */
  hint?: string;
  /** End the hint with the shortcut. */
  keys?: boolean;
  tone: Tone;
  learned?: { heard: string; meant: string };
  /** How long it stays. */
  ms: number;
  /** While it shows, the shortcut pastes this entry's words. */
  again?: string;
}

/** What gets a kept recording going again. */
export type Fix = "key" | "unlock" | "billing" | "again" | "none";

export interface Trouble {
  /** What happened. */
  say: string;
  /** What to do, continuing "Your recording is safe." `it` becomes `them`. */
  next: string;
  fix: Fix;
}

const connection: Trouble = {
  say: "YapYap can't reach OpenAI.",
  next: "Check your connection, then try again.",
  fix: "again",
};
const silence: Trouble = {
  say: "OpenAI isn't answering.",
  next: "Try again in a moment.",
  fix: "again",
};
const liveOnly: Trouble = {
  say: "The live words stopped early.",
  next: "Try again to send the whole recording.",
  fix: "again",
};

const troubles: Readonly<Record<string, Trouble>> = {
  key_missing: {
    say: "YapYap needs your OpenAI key.",
    next: "Add your key and YapYap will finish it.",
    fix: "key",
  },
  key_format: {
    say: "YapYap can't use your saved key.",
    next: "Add your key again and YapYap will finish it.",
    fix: "key",
  },
  credential_invalid: {
    say: "YapYap can't use your saved key.",
    next: "Add your key again and YapYap will finish it.",
    fix: "key",
  },
  credential_access_denied: {
    say: "Your saved key is locked.",
    next: "Unlock it and YapYap will finish it.",
    fix: "unlock",
  },
  stopped: {
    say: "You stopped waiting.",
    next: "Try again when you're ready.",
    fix: "again",
  },
  transcription_empty: {
    say: "No words in that recording.",
    next: "Play it to hear what YapYap heard.",
    fix: "again",
  },
  transcription_audio_too_large: {
    say: "That recording is too long for OpenAI.",
    next: "Save it if you want to keep it.",
    fix: "none",
  },
  validation_network_failed: connection,
  validation_tls_failed: connection,
  live_tls_failed: connection,
  live_disconnected: connection,
  validation_timeout: silence,
  validation_provider_unavailable: silence,
  transcription_timeout: silence,
  transcription_busy: silence,
  transcription_provider_unavailable: silence,
  live_timeout: silence,
  live_provider_unavailable: silence,
  live_incomplete: liveOnly,
  live_backlog: liveOnly,
  live_audio_invalid: liveOnly,
  live_response_invalid: liveOnly,
  live_response_too_large: liveOnly,
  live_stale_stream: liveOnly,
  live_busy: liveOnly,
};

export function troubleFor(code: string): Trouble {
  if (Object.hasOwn(troubles, code)) return troubles[code];
  if (code.endsWith("_unauthorized"))
    return {
      say: "OpenAI didn't accept your key.",
      next: "Add a working key and YapYap will finish it.",
      fix: "key",
    };
  if (code.endsWith("_forbidden") || code.endsWith("_model_unavailable"))
    return {
      say: "Your key isn't allowed to transcribe.",
      next: "Use a key with full access and YapYap will finish it.",
      fix: "key",
    };
  if (code.endsWith("_rate_limited"))
    return {
      say: "Your OpenAI account has hit a limit.",
      next: "Check your credit, then try again.",
      fix: "billing",
    };
  if (isKeyProblem(code))
    return {
      say: "YapYap can't get to your saved key.",
      next: "Try again, or add your key again.",
      fix: "unlock",
    };
  return {
    say: "OpenAI couldn't turn that into words.",
    next: "Try again in a moment.",
    fix: "again",
  };
}

/** What to do about one or more kept recordings. */
export function troubleNext(trouble: Trouble, count: number): string {
  if (count === 1) return `Your recording is safe. ${trouble.next}`;
  const next = trouble.next.replace("finish it", "finish them");
  return `Your ${count} recordings are safe. ${next}`;
}

export function keptNotice(code: string): Notice {
  return {
    text: troubleFor(code).say,
    hint: "Your recording is safe. Open YapYap to finish it.",
    tone: "warn",
    ms: 8000,
  };
}

/** Why the words weren't pasted, and how to paste them after all. */
export function refusedNotice(code: string, entry: string): Notice {
  const say = (text: string, hint: string, keys = true): Notice => ({
    text,
    hint,
    keys,
    tone: "warn",
    ms: 15_000,
    again: entry,
  });
  switch (code) {
    case "insertion_nowhere_to_paste":
    case "insertion_self_focused":
      return say("Nowhere to paste that.", "Click a text box, then press");
    case "insertion_focus_changed":
      return say("You clicked somewhere else.", "Click a text box, then press");
    case "insertion_caret_moved":
      return say("Your cursor moved.", "Click where the words go, then press");
    case "insertion_accessibility_denied":
      return say(
        "YapYap can't type here yet.",
        "Open YapYap to allow it.",
        false,
      );
    case "insertion_modifiers_held":
      return say("Keys were held down.", "Let go of them, then press");
    case "insertion_clipboard_busy":
    case "insertion_clipboard_changed":
    case "insertion_clipboard_write_failed":
      return say("Another app is using the clipboard.", "To try again, press");
    case "insertion_paste_uncertain":
    case "insertion_paste_already_attempted":
      return say("YapYap can't tell if that pasted.", "If it didn't, press");
    default:
      return say("Couldn't paste that.", "To try again, press");
  }
}

/** How to let YapYap type in other apps, once System Settings is open. */
export function typingSteps(setting: TypingSetting | null | undefined): string {
  return setting === "override"
    ? "Click +, add YapYap, then choose Override System Protections."
    : "Add YapYap to the list that opens, or turn it on if it's already there.";
}

/** Why the microphone didn't start. */
export function microphoneNotice(code: string): Notice {
  const say = (text: string, hint: string): Notice => ({
    text,
    hint,
    tone: "warn",
    ms: 6000,
  });
  switch (code) {
    case "microphone_denied":
      return say(
        "YapYap can't hear you.",
        "Open YapYap to allow the microphone.",
      );
    case "microphone_device_missing":
    case "microphone_unavailable":
      return say("No microphone found.", "Connect one, then try again.");
    default:
      return say(
        "Your microphone didn't start.",
        "Try again, or pick another one in Settings.",
      );
  }
}

/** A recording that stopped by itself, once its words are in. */
export function endedNotice(reason: "lost" | "limit", minutes: number): Notice {
  const [text, hint] =
    reason === "lost"
      ? [
          "Your microphone disconnected.",
          "That's what YapYap heard until then.",
        ]
      : [
          `Stopped after ${minutes} minutes.`,
          "YapYap can't record longer than that.",
        ];
  return { text, hint, tone: "warn", ms: 6000 };
}

/** The result of the paste test, in Settings. */
export function pasteTestResult(code: string | null): string {
  if (code === null) return "It works. YapYap pasted a short line there.";
  const { text } = refusedNotice(code, "");
  return code === "insertion_self_focused"
    ? "YapYap was still in front. Try again, and click into another app."
    : text;
}

export function keyMessage(code: string): string {
  switch (code) {
    case "key_empty":
      return "Paste your key first.";
    case "key_format":
      return "That doesn't look like a key. Copy it again without spaces.";
    case "validation_unauthorized":
      return "OpenAI didn't accept that key.";
    case "credential_access_denied":
      return "Your key store is locked. Unlock it, then try again.";
    default:
      return "YapYap couldn't save that. Try again.";
  }
}
