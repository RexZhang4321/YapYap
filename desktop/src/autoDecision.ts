// On-device decisions about optional processing passes. No network, no text
// leaves this module: callers record only the outcome, reason and duration.

export type CleanupReason =
  | "fillers"
  | "self_correction"
  | "stutter"
  | "punctuation"
  | "capitalization"
  | "spacing"
  | "already_clean"
  | "too_short";
export interface CleanupDecision {
  run: boolean;
  reason: CleanupReason;
}

// Hesitation sounds. Quoted or embedded forms are content, not filler.
const FILLER = /(^|[^\p{L}\p{N}_'`"“”])(uh|um|erm)(?=$|[^\p{L}\p{N}_'`"“”])/iu;
// Spoken self-corrections: the speaker retracts what came just before.
const CORRECTION = /(^|[^\p{L}'])(no,? wait|wait,? no|no no|i mean|scratch that|strike that|sorry,|actually,? no|or rather|let me rephrase|correction:?|what i meant)(?=$|[^\p{L}'])/iu;
// Hesitation phrases that carry no content when used as filler.
const SOFT_FILLER = /(^|[^\p{L}'])(you know|like,|kind of like|basically|i guess)(?=$|[^\p{L}'])/giu;
// Short function words a speaker repeats while restarting ("I I think").
const STUTTER_WORDS = new Set(["i", "the", "a", "an", "to", "and", "we", "it", "you", "he", "she", "they",
  "that", "this", "is", "of", "in", "on", "so", "but", "my", "if", "for", "with", "can", "will"]);
const TERMINAL = /[.!?…。！？]["'”’)\]]*$/u;
// Han and kana are written without spaces; count each character as a word.
const WORD = /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]|[\p{L}\p{N}]+/gu;
const CASED_START = /^[^\p{L}\p{N}]*\p{Ll}/u;
// A sentence end followed by a lowercase letter (but not e.g. "3.5" or "a.m.").
const LOWER_AFTER_STOP = /\p{L}{2,}[.!?]\s+\p{Ll}/u;
const BAD_SPACING = /\s[,.;:!?](?!\S)| {2,}/u;
const LONG_RUN_WORDS = 25;

function hasStutter(text: string): boolean {
  const words = text.toLowerCase().match(/[\p{L}\p{N}']+/gu) ?? [];
  for (let i = 1; i < words.length; i++) {
    if (words[i] === words[i - 1] && STUTTER_WORDS.has(words[i])) return true;
    // Restarted phrase: "we should we should go".
    if (i >= 3 && words[i] === words[i - 2] && words[i - 1] === words[i - 3]
      && (STUTTER_WORDS.has(words[i - 1]) || STUTTER_WORDS.has(words[i]))) return true;
  }
  return false;
}

function longestUnpunctuatedRun(text: string): number {
  let longest = 0;
  for (const part of text.split(/[.,;:!?…。！？，；、\n]/u)) {
    const words = part.match(WORD)?.length ?? 0;
    if (words > longest) longest = words;
  }
  return longest;
}

/**
 * Decide whether the cleanup pass is worth a request. Cleanup fixes
 * punctuation, capitalization and spacing, and may delete fillers, stutters
 * and words the speaker retracted, so it runs only when one of those shows. Transcription models usually return punctuated
 * text, so most dictations skip a round trip.
 */
export function decideCleanup(transcript: string): CleanupDecision {
  const text = transcript.trim();
  const words = text.match(WORD)?.length ?? 0;
  if (CORRECTION.test(text)) return { run: true, reason: "self_correction" };
  if (FILLER.test(text) || (text.match(SOFT_FILLER)?.length ?? 0) >= 2)
    return { run: true, reason: "fillers" };
  if (hasStutter(text)) return { run: true, reason: "stutter" };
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
  self_correction: "you corrected yourself",
  stutter: "repeated or restarted words",
  punctuation: "punctuation missing",
  capitalization: "capitalization off",
  spacing: "spacing off",
  already_clean: "already clean",
  too_short: "too short to need it",
};
