// One dictation, from pressing the shortcut to its final words. Where the words
// go is up to `Dictations`.
import { decideCleanup } from "./autoDecision.ts";
import { type Clock, pause, within } from "./clock.ts";
import { LiveTranscription, type StreamingSTT } from "./liveTranscription.ts";
import type { Preferences } from "./preferences.ts";
import type { Recorder, Recording, Take } from "./recorder.ts";
import { Timings } from "./timings.ts";

export interface WordServices {
  live: StreamingSTT;
  transcribe(wav: Blob, profile: string): Promise<string>;
  tidy(text: string, profile: string): Promise<string>;
  /** Applies learned fixes. Returns the text unchanged if it can't. */
  personalize(text: string): Promise<string>;
  /** The kind of app in front, so tidying can match it. */
  appProfile(): Promise<string>;
}

export type Outcome =
  | { kind: "words"; text: string; original: string | null }
  | { kind: "nothing" }
  | { kind: "trouble"; code: string }
  | { kind: "cancelled" };

interface Reports {
  changed(): void;
  level(rms: number): void;
  /** The recording stopped by itself. */
  ended(reason: "lost" | "limit"): void;
}

/** The loudest 50 ms of a recording without speech stays below this. */
const AUDIBLE = 0.004;
// A connection that says nothing for this long after the last sound is stuck.
// Without a second way to get the words, it gets more time.
const QUIET_MS = 2500;
const QUIET_ONLY_WAY_MS = 8000;
const TRANSCRIPTION_PATIENCE = 100_000;
const BUSY_PATIENCE = 60_000;
const BUSY_RETRY = 700;
const TIDY_PATIENCE = 10_000;
export const PROFILE_PATIENCE = 250;
const MAX_WORDS = 1024 * 1024;
const MAX_TIDIED_BYTES = 64 * 1024;

/** These fail the same way however the audio is sent. */
export function isKeyProblem(code: string): boolean {
  return (
    code.startsWith("key_") ||
    code.startsWith("credential_") ||
    code.endsWith("_unauthorized")
  );
}

function usableTidying(text: unknown): text is string {
  return (
    typeof text === "string" &&
    text.trim().length > 0 &&
    new TextEncoder().encode(text).byteLength <= MAX_TIDIED_BYTES &&
    // Control characters could run something in a terminal.
    !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(
      text,
    )
  );
}

export class Dictation {
  readonly id = crypto.randomUUID();
  readonly at = Date.now();
  readonly pressedAt: number;
  phase: "recording" | "processing" | "over" = "recording";
  /** Since when someone waits for its words. */
  awaitedSince = 0;
  /** The words at that moment. More may follow. */
  heardWhenStopped = "";
  readonly take: Take;
  readonly live: LiveTranscription | null;
  recording: Recording | null = null;
  timings: Timings;
  private readonly profile: Promise<string>;
  private interrupt: ((outcome: Outcome) => void) | null = null;

  constructor(
    private readonly services: WordServices,
    recorder: Recorder,
    private readonly preferences: Readonly<Preferences>,
    private readonly clock: Clock,
    reports: Reports,
  ) {
    this.pressedAt = clock.now();
    this.timings = new Timings(clock.now);
    // The microphone goes first: every millisecond it waits is a lost syllable.
    this.take = recorder.record(preferences.microphone, {
      level: reports.level,
      audio: (pcm16) => this.live?.push(pcm16),
      gap: (code) => this.live?.fail(code),
      ended: reports.ended,
    });
    this.profile = within(
      clock,
      PROFILE_PATIENCE,
      services.appProfile(),
      "profile_timeout",
    ).catch(() => "general");
    this.live =
      preferences.showWords || preferences.check !== "always"
        ? new LiveTranscription(
            services.live,
            reports.changed,
            clock,
            this.profile,
          )
        : null;
  }

  /** Nothing in it was loud enough to be speech. */
  get silent(): boolean {
    return this.take.peak < AUDIBLE;
  }

  /** The words so far, which are neither final nor complete. */
  get heard(): string {
    return this.live?.text.trim() ?? "";
  }

  finish(): Promise<Outcome> {
    return this.process(() => this.understand());
  }

  /** Transcribes the kept recording once more. */
  again(recording: Recording): Promise<Outcome> {
    return this.process(() => this.transcribe(recording));
  }

  /** Stops everything and forgets the recording. */
  cancel(): void {
    this.phase = "over";
    this.live?.cancel();
    this.take.cancel();
    this.interrupt?.({ kind: "cancelled" });
  }

  /** Stops waiting for the words, but keeps the recording. */
  async stopWaiting(): Promise<void> {
    this.recording ??= await this.take.stop();
    this.live?.cancel();
    this.interrupt?.({ kind: "trouble", code: "stopped" });
  }

  private async process(work: () => Promise<Outcome>): Promise<Outcome> {
    this.phase = "processing";
    this.awaitedSince = this.clock.now();
    this.heardWhenStopped = this.heard;
    this.timings = new Timings(this.clock.now);
    const interrupted = new Promise<Outcome>((resolve) => {
      this.interrupt = resolve;
    });
    const outcome = await Promise.race([
      work().catch((code: unknown): Outcome => ({
        kind: "trouble",
        code: String(code),
      })),
      interrupted,
    ]);
    this.interrupt = null;
    this.phase = "over";
    return outcome;
  }

  private async understand(): Promise<Outcome> {
    const { take, live, timings } = this;
    const { check } = this.preferences;
    const stopped = take.stop().then((recording) => {
      this.recording = recording;
      return recording;
    });
    let problem: string | null = null;
    await take.handedOver;
    timings.mark("closing");
    if (live && check === "always") live.cancel();
    else if (live) {
      try {
        const words = await live.finish(
          check === "never" ? QUIET_ONLY_WAY_MS : QUIET_MS,
        );
        timings.mark("live");
        // The recording has served its purpose; no need to wait for a copy.
        if (words.trim()) return await this.polish(words.trim());
      } catch (code) {
        timings.mark("live");
        problem = String(code);
      }
    }
    const recording = await stopped;
    // Silence doesn't need a second opinion.
    if (!recording || this.silent) return { kind: "nothing" };
    if (problem && (check === "never" || isKeyProblem(problem)))
      return { kind: "trouble", code: problem };
    if (check === "never") return { kind: "nothing" };
    return this.transcribe(recording);
  }

  private async transcribe({ wav }: Recording): Promise<Outcome> {
    const words = (await this.upload(wav)).trim();
    this.timings.mark("recording");
    return words ? this.polish(words) : { kind: "nothing" };
  }

  private async upload(wav: Blob): Promise<string> {
    const profile = await this.profile;
    const since = this.clock.now();
    for (;;) {
      try {
        const words: unknown = await within(
          this.clock,
          TRANSCRIPTION_PATIENCE,
          this.services.transcribe(wav, profile),
          "transcription_timeout",
        );
        if (
          typeof words !== "string" ||
          words.length > MAX_WORDS ||
          words.includes("\0")
        )
          throw "transcription_response_invalid";
        return words;
      } catch (code) {
        if (code === "transcription_empty") return "";
        const tryAgain =
          code === "transcription_busy" &&
          this.phase !== "over" &&
          this.clock.now() - since < BUSY_PATIENCE;
        if (!tryAgain) throw code;
      }
      await pause(this.clock, BUSY_RETRY);
    }
  }

  private async polish(words: string): Promise<Outcome> {
    const said = await this.services.personalize(words);
    if (!this.preferences.tidy || !decideCleanup(said).run)
      return { kind: "words", text: said, original: null };
    let tidied = said;
    try {
      const result: unknown = await within(
        this.clock,
        TIDY_PATIENCE,
        this.services.tidy(said, await this.profile),
        "cleanup_timeout",
      );
      if (usableTidying(result)) tidied = result.trim();
    } catch {
      // The words are fine the way they were said.
    }
    this.timings.mark("tidying");
    return {
      kind: "words",
      text: tidied,
      original: tidied === said ? null : said,
    };
  }
}
