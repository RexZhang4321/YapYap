// Local personalization: vocabulary, learned fixes and app context. Everything
// is stored by native code in the app's data folder; nothing leaves the device
// except keyword hints and a one-line app profile sent with OpenAI requests.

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

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export const MAX_TERM_CHARS = 64;

/** Applies learned fixes and vocabulary casing. Never fails the dictation. */
export async function personalize(invoke: Invoke, text: string): Promise<string> {
  try {
    const result = await invoke<unknown>("personalize_transcript", { text });
    return typeof result === "string" && result.trim() ? result : text;
  } catch {
    return text;
  }
}

/** Splits user input into vocabulary entries: one per line or comma. */
export function parseTerms(input: string): string[] {
  return input
    .split(/[\n,]/)
    .map((term) => term.trim().replace(/\s+/g, " "))
    .filter((term) => term.length > 0 && [...term].length <= MAX_TERM_CHARS && !/[<>]/.test(term));
}

export function addTerms(data: Personalization, input: string): Personalization {
  const terms = [...data.terms];
  for (const text of parseTerms(input)) {
    const existing = terms.findIndex((term) => term.text.toLowerCase() === text.toLowerCase());
    if (existing >= 0) terms[existing] = { ...terms[existing], text, learned: false };
    else terms.push({ text, learned: false, uses: 0 });
  }
  return { ...data, terms };
}

export function learnedMessage(learned: readonly Learned[]): string {
  const items = learned.map((item) =>
    item.heard.toLowerCase() === item.meant.toLowerCase()
      ? `“${item.meant}”`
      : `“${item.heard}” → “${item.meant}”`,
  );
  return `Learned ${items.join(", ")} from your edit.`;
}
