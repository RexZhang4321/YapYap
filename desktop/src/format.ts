/** How long ago something was said. */
export function ago(at: number, now: number): string {
  const minutes = Math.floor((now - at) / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return hours === 1 ? "1 hour ago" : `${hours} hours ago`;
  const days = Math.floor(hours / 24);
  return days === 1 ? "Yesterday" : `${days} days ago`;
}

/** A recording's length, such as 0:06. */
export function clock(seconds: number): string {
  const whole = Math.max(1, Math.round(seconds));
  return `${Math.floor(whole / 60)}:${String(whole % 60).padStart(2, "0")}`;
}

/** "0.3 seconds" */
export function seconds(ms: number): string {
  const value = Math.max(0.1, ms / 1000);
  return value < 10
    ? `${value.toFixed(1)} seconds`
    : `${Math.round(value)} seconds`;
}

/** Loudness over a recording, as bar heights from 0 to 1. */
export function waveform(
  levels: readonly number[],
  bars: number,
  loudness: (rms: number) => number,
): number[] {
  return Array.from({ length: bars }, (_, index) => {
    const from = Math.floor((index * levels.length) / bars);
    const to = Math.max(
      from + 1,
      Math.floor(((index + 1) * levels.length) / bars),
    );
    return loudness(Math.max(0, ...levels.slice(from, to)));
  });
}

/** Chinese and Japanese are written without spaces, unlike Korean. */
const UNSPACED =
  /[\u2e80-\u312f\u3190-\u9fff\uf900-\ufaff\uff00-\uffef\u{20000}-\u{3ffff}]/u;

/**
 * The words with a space in front, if they would otherwise stick to `before`.
 * `apart_from` in insertion_shared.rs does the same for other apps.
 */
export function apartFrom(before: string, words: string): string {
  const last = /[\p{L}\p{N}.,;:!?…)\]}%”’»]$/u.exec(before)?.[0];
  const first = /^[\p{L}\p{N}([{“‘«"']/u.exec(words)?.[0];
  const apart = last && first && !UNSPACED.test(last) && !UNSPACED.test(first);
  return apart ? ` ${words}` : words;
}
