// On-device decisions about optional processing passes. No network, no text
// leaves this module: callers record only the outcome, reason and duration.

export type CleanupReason =
  | "fillers"
  | "punctuation"
  | "capitalization"
  | "spacing"
  | "already_clean"
  | "too_short";
export interface CleanupDecision {
  run: boolean;
  reason: CleanupReason;
}

// Only the hesitation sounds the native cleanup guard allows it to delete.
// Anything else (repeats, "like") cannot be changed by cleanup, so it is not
// a reason to spend a request.
const FILLER = /(^|[^\p{L}\p{N}_'`"“”])(uh|um|erm)(?=$|[^\p{L}\p{N}_'`"“”])/iu;
const TERMINAL = /[.!?…。！？]["'”’)\]]*$/u;
// Han and kana are written without spaces; count each character as a word.
const WORD = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]|[\p{L}\p{N}]+/gu;
const CASED_START = /^[^\p{L}\p{N}]*\p{Ll}/u;
// A sentence end followed by a lowercase letter (but not e.g. "3.5" or "a.m.").
const LOWER_AFTER_STOP = /\p{L}{2,}[.!?]\s+\p{Ll}/u;
const BAD_SPACING = /\s[,.;:!?](?!\S)| {2,}/u;
const LONG_RUN_WORDS = 25;

function longestUnpunctuatedRun(text: string): number {
  let longest = 0;
  for (const part of text.split(/[.,;:!?…。！？，；、\n]/u)) {
    const words = part.match(WORD)?.length ?? 0;
    if (words > longest) longest = words;
  }
  return longest;
}

/**
 * Decide whether the cleanup pass is worth a request. Cleanup can only fix
 * punctuation, capitalization, spacing and uh/um/erm, so it runs only when
 * one of those is visibly off. Transcription models usually return punctuated
 * text, so most dictations skip a round trip.
 */
export function decideCleanup(transcript: string): CleanupDecision {
  const text = transcript.trim();
  const words = text.match(WORD)?.length ?? 0;
  if (FILLER.test(text)) return { run: true, reason: "fillers" };
  // One or two words are usually a field value; a forced period hurts more.
  if (words <= 2) return { run: false, reason: "too_short" };
  if (!TERMINAL.test(text) || longestUnpunctuatedRun(text) > LONG_RUN_WORDS)
    return { run: true, reason: "punctuation" };
  if (CASED_START.test(text) || LOWER_AFTER_STOP.test(text))
    return { run: true, reason: "capitalization" };
  if (BAD_SPACING.test(text)) return { run: true, reason: "spacing" };
  return { run: false, reason: "already_clean" };
}

export type TranscriptSource = "live" | "full_audio" | "full_audio_fallback";

export const cleanupReasonText: Record<CleanupReason, string> = {
  fillers: "spoken fillers found",
  punctuation: "punctuation missing",
  capitalization: "capitalization off",
  spacing: "spacing off",
  already_clean: "already clean",
  too_short: "too short to need it",
};
