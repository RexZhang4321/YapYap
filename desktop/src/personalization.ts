// Local personalization: vocabulary, learned fixes, app context and on-screen
// word hints. Vocabulary and fixes are stored by native code in the app's data
// folder; on-screen words stay in native memory only for that dictation (YapYap
// Dev also keeps the last list for its Dev tab). Only
// keyword hints and a one-line app profile are sent with OpenAI requests—never
// surrounding sentences, app names or window titles.

export interface Term {
  text: string;
  learned: boolean;
  uses: number;
}
export interface Correction {
  heard: string;
  meant: string;
  count: number;
}
export interface Personalization {
  appContext: boolean;
  screenWords: boolean;
  learnCorrections: boolean;
  terms: Term[];
  corrections: Correction[];
}
export interface Learned {
  heard: string;
  meant: string;
  /** True once the fix replaces text automatically (seen twice). */
  rule: boolean;
}
/** A learned replace rule is applied after this many sightings. */
export const RULE_MIN_COUNT = 2;

export const MAX_TERM_CHARS = 64;

/** Splits user input into vocabulary entries: one per line or comma. */
export function parseTerms(input: string): string[] {
  return input
    .split(/[\n,]/)
    .map((term) => term.trim().replace(/\s+/g, " "))
    .filter((term) => term.length > 0);
}

/** Why an entry can't be used, or null. Native code has the same limits. */
export function termProblem(term: string): string | null {
  if ([...term].length > MAX_TERM_CHARS)
    return `Keep it under ${MAX_TERM_CHARS} characters. This is for names and short phrases.`;
  if (/[<>]/.test(term)) return "Leave out < and >.";
  return null;
}

/** Adds entries at the front, or updates how existing ones are written. */
export function addTerms(
  data: Personalization,
  added: readonly string[],
): Personalization {
  const lower = new Set(added.map((term) => term.toLowerCase()));
  const uses = (text: string) =>
    data.terms.find((term) => term.text.toLowerCase() === text.toLowerCase())
      ?.uses ?? 0;
  return {
    ...data,
    terms: [
      ...added.map((text) => ({ text, learned: false, uses: uses(text) })),
      ...data.terms.filter((term) => !lower.has(term.text.toLowerCase())),
    ],
  };
}
