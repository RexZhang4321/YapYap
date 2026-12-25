// What the overlay shows, sent to its own window through native code. Mirrors
// overlay::Snapshot in src-tauri/src/overlay.rs, which checks it again.
export type OverlayPhase =
  | "hidden"
  /** Recording. Any text is words as they arrive. */
  | "listening"
  /** Turning the recording into words. */
  | "working"
  /** The words are in place. */
  | "done"
  /** Something to read. */
  | "notice";

/** All is well, the user needs to act, or it passes by itself. */
export type Tone = "voice" | "warn" | "quiet";

export interface OverlayContent {
  phase: OverlayPhase;
  text: string;
  /** A notice's second line, followed by `keys` drawn as key caps. */
  hint: string;
  keys: string[];
  tone: Tone;
  learned: { heard: string; meant: string } | null;
}
export interface OverlaySnapshot extends OverlayContent {
  epoch: number;
  revision: number;
}

export const MAX_OVERLAY_TEXT = 2048; // UTF-16 units; only the end is shown.
const MAX_HINT = 256;
const MAX_LEARNED = 256;
const MAX_KEYS = 6;
const MAX_KEY = 32;

export const nothingShown: OverlayContent = Object.freeze({
  phase: "hidden",
  text: "",
  hint: "",
  keys: [],
  tone: "voice",
  learned: null,
});

/**
 * The end of a long text. It starts at the same place for a while, so growing
 * text doesn't rewrap with every word. Never cuts an emoji in half.
 */
export function tail(text: string, most: number): string {
  if (text.length <= most) return text;
  const step = most / 4;
  const kept = text.slice(Math.ceil((text.length - most) / step) * step);
  const first = kept.charCodeAt(0);
  return first >= 0xdc00 && first <= 0xdfff ? kept.slice(1) : kept;
}
/** The start of a text, without cutting an emoji in half. */
export function head(text: string, most: number): string {
  const kept = text.slice(0, most);
  const last = kept.charCodeAt(kept.length - 1);
  return last >= 0xd800 && last <= 0xdbff && kept.length < text.length
    ? kept.slice(0, -1)
    : kept;
}

/** Cuts everything to what native code accepts. */
export function bounded(content: OverlayContent): OverlayContent {
  const { learned } = content;
  return {
    ...content,
    text: tail(content.text, MAX_OVERLAY_TEXT),
    hint: head(content.hint, MAX_HINT),
    keys: content.keys.slice(0, MAX_KEYS).map((key) => head(key, MAX_KEY)),
    learned: learned && {
      heard: head(learned.heard, MAX_LEARNED),
      meant: head(learned.meant, MAX_LEARNED),
    },
  };
}

const phases = ["hidden", "listening", "working", "done", "notice"];
const tones = ["voice", "warn", "quiet"];

/** Rejects stale updates, such as a snapshot fetched while starting. */
export class OverlayReceiver {
  private epoch = -1;
  private revision = -1;
  accept(snapshot: OverlaySnapshot): boolean {
    const { epoch, revision } = snapshot;
    if (
      !Number.isSafeInteger(epoch) ||
      !Number.isSafeInteger(revision) ||
      epoch < this.epoch ||
      (epoch === this.epoch && revision <= this.revision) ||
      !phases.includes(snapshot.phase) ||
      !tones.includes(snapshot.tone) ||
      typeof snapshot.text !== "string" ||
      typeof snapshot.hint !== "string" ||
      !Array.isArray(snapshot.keys)
    )
      return false;
    this.epoch = epoch;
    this.revision = revision;
    return true;
  }
}

function same(a: OverlayContent | null, b: OverlayContent): boolean {
  return a !== null && JSON.stringify(a) === JSON.stringify(b);
}

// Sends one update at a time and skips those overtaken meanwhile. A slow show
// can't land after a later hide, and a failing overlay never stops dictation.
export class OverlayController {
  private next: OverlayContent | null = null;
  private shown: OverlayContent | null = null;
  private sending = false;
  private owner: { epoch: number; revision: number } | null = null;

  constructor(
    private readonly claim: () => Promise<{ epoch: number; revision: number }>,
    private readonly send: (snapshot: OverlaySnapshot) => Promise<void>,
    private readonly failed: () => void = () => {},
  ) {}

  update(content: OverlayContent): void {
    this.next = bounded(content);
    if (!this.sending) void this.flush();
  }

  private async flush() {
    this.sending = true;
    while (this.next) {
      const content = this.next;
      this.next = null;
      if (same(this.shown, content)) continue;
      try {
        this.owner ??= await this.claim();
        this.owner.revision += 1;
        await this.send({ ...this.owner, ...content });
        this.shown = content;
      } catch {
        // Unknown what is on screen now, so the next update is sent for sure.
        this.shown = null;
        this.failed();
      }
    }
    this.sending = false;
  }
}
