// One dictation, from pressing the shortcut to its final words. Where the words
// go is up to `Dictations`.
import { decideCleanup } from "./autoDecision.ts";
import { type Clock, pause, within } from "./clock.ts";
import { LiveTranscription, type StreamingSTT } from "./liveTranscription.ts";
import type { Engine, Preferences } from "./preferences.ts";
import type { Recorder, Recording, Take } from "./recorder.ts";
import { Timings } from "./timings.ts";

export interface WordServices {
  live: StreamingSTT;
  transcribe(
    wav: Uint8Array,
    profile: string,
    sessionId?: string,
  ): Promise<string>;
  tidy(text: string, profile: string): Promise<string>;
  /** Applies learned fixes. Returns the text unchanged if it can't. */
  personalize(text: string): Promise<string>;
  /** The kind of app in front, so tidying can match it. */
  appProfile(): Promise<string>;
  /** Starts reading the words on screen in the background, as spelling hints. */
  readScreenWords(sessionId: string): Promise<void>;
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
const HAS_WORD = /[\p{L}\p{N}]/u;
const STALE = Symbol("stale");

/** These fail the same way however the audio is sent. */
export function isKeyProblem(code: string): boolean {
  return (
    code.startsWith("key_") ||
    code.startsWith("credential_") ||
    code.endsWith("_unauthorized")
  );
}

/** The speech route used for a dictation under these preferences. */
export function effectiveEngine(
  preferences: Pick<Preferences, "engine" | "tidy" | "check">,
): Engine {
  return preferences.tidy &&
    preferences.check !== "always" &&
    preferences.engine !== "live"
    ? preferences.engine
    : "live";
}

/** Stream engines a dictation opens, and pre-warming keeps ready. */
export function streamEngines(
  preferences: Pick<Preferences, "engine" | "tidy" | "check" | "showWords">,
): Engine[] {
  const effective = effectiveEngine(preferences);
  if (effective === "live") {
    return preferences.showWords || preferences.check !== "always"
      ? ["live"]
      : [];
  }
  return preferences.showWords ? ["live", effective] : [effective];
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
  readonly realtime: LiveTranscription | null;
  recording: Recording | null = null;
  timings: Timings;
  private readonly effectiveEngine: Engine;
  private readonly profile: Promise<string>;
  private attempt = 0;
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
    this.effectiveEngine = effectiveEngine(preferences);
    // The microphone goes first: every millisecond it waits is a lost syllable.
    this.take = recorder.record(preferences.microphone, {
      level: reports.level,
      audio: (pcm16) => {
        this.live?.push(pcm16);
        this.realtime?.push(pcm16);
      },
      gap: (code) => {
        this.live?.fail(code);
        this.realtime?.fail(code);
      },
      ended: reports.ended,
    });
    // Only once the microphone really runs: a refused one means nothing is read.
    void this.take.opened.then(
      () => {
        if (this.phase !== "over")
          void services.readScreenWords(this.id).catch(() => {});
      },
      () => {},
    );
    this.profile = within(
      clock,
      PROFILE_PATIENCE,
      services.appProfile(),
      "profile_timeout",
    ).catch(() => "general");
    const streams = streamEngines(preferences);
    this.realtime =
      this.effectiveEngine !== "live"
        ? new LiveTranscription(
            services.live,
            () => {},
            clock,
            this.profile,
            this.effectiveEngine,
            undefined,
            this.id,
          )
        : null;
    this.live = streams.includes("live")
      ? new LiveTranscription(
          services.live,
          reports.changed,
          clock,
          this.profile,
          "live",
          undefined,
          this.id,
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
    return this.process((attempt) => this.understand(attempt));
  }

  /** Transcribes the kept recording once more. */
  again(recording: Recording): Promise<Outcome> {
    return this.process((attempt) => this.transcribe(recording, attempt));
  }

  /** Stops everything and forgets the recording. */
  cancel(): void {
    this.attempt++;
    this.phase = "over";
    this.live?.cancel();
    this.realtime?.cancel();
    this.take.cancel();
    this.finishInterrupt({ kind: "cancelled" });
  }

  /** Stops waiting for the words, but keeps the recording. */
  async stopWaiting(): Promise<void> {
    if (this.phase === "over") return;
    const stopping = ++this.attempt;
    this.live?.cancel();
    this.realtime?.cancel();
    this.recording ??= await this.take.stop();
    if (this.attempt !== stopping) return;
    this.phase = "over";
    this.finishInterrupt({ kind: "trouble", code: "stopped" });
  }

  private check(attempt: number): void {
    if (this.attempt !== attempt || this.phase === "over") throw STALE;
  }

  private finishInterrupt(outcome: Outcome): void {
    const interrupt = this.interrupt;
    this.interrupt = null;
    interrupt?.(outcome);
  }

  private async process(
    work: (attempt: number) => Promise<Outcome>,
  ): Promise<Outcome> {
    const attempt = ++this.attempt;
    this.phase = "processing";
    this.awaitedSince = this.clock.now();
    this.heardWhenStopped = this.heard;
    this.timings = new Timings(this.clock.now);
    const interrupted = new Promise<Outcome>((resolve) => {
      this.interrupt = resolve;
    });
    const outcome = await Promise.race([
      work(attempt)
        .catch((code: unknown): Outcome | Promise<Outcome> =>
          code === STALE
            ? interrupted
            : { kind: "trouble", code: String(code) },
        )
        .then((result) => (this.attempt === attempt ? result : interrupted)),
      interrupted,
    ]);
    if (this.attempt === attempt) {
      this.interrupt = null;
      this.phase = "over";
    }
    return outcome;
  }

  private async understand(attempt: number): Promise<Outcome> {
    const { take, live, realtime, timings } = this;
    const { check } = this.preferences;
    const stopped = take.stop().then((recording) => {
      this.recording = recording;
      return recording;
    });
    await take.handedOver;
    this.check(attempt);
    timings.mark("closing");
    timings.engine = this.effectiveEngine;

    if (realtime) {
      if (this.silent) {
        realtime.cancel();
        live?.cancel();
        await stopped;
        this.check(attempt);
        return { kind: "nothing" };
      }
      const liveQuietMs = check === "never" ? QUIET_ONLY_WAY_MS : QUIET_MS;
      const realtimeQuietMs =
        !live && check === "never" ? QUIET_ONLY_WAY_MS : QUIET_MS;
      const livePromise: Promise<
        { ok: true; words: string } | { ok: false; code: string }
      > | null = live
        ? live.finish(liveQuietMs).then(
            (words) => ({ ok: true as const, words }),
            (code: unknown) => ({ ok: false as const, code: String(code) }),
          )
        : null;

      let confirmedRealtime: string | null = null;
      let realtimeProblem: string | null = null;
      try {
        const reply = await realtime.finish(realtimeQuietMs);
        this.check(attempt);
        timings.mark("realtime");
        const trimmed = reply.trim();
        if (trimmed && usableTidying(trimmed)) {
          if (!live || HAS_WORD.test(live.text)) {
            live?.cancel();
            timings.fallback = false;
            return await this.polish(trimmed, attempt, true);
          }
          confirmedRealtime = trimmed;
        } else if (trimmed) {
          realtimeProblem =
            new TextEncoder().encode(trimmed).byteLength > MAX_TIDIED_BYTES
              ? "live_response_too_large"
              : "live_response_invalid";
        }
      } catch (code) {
        this.check(attempt);
        timings.mark("realtime");
        realtimeProblem = String(code);
      }

      let problem: string | null = realtimeProblem;
      if (livePromise) {
        const liveResult = await livePromise;
        this.check(attempt);
        timings.mark("live");
        if (liveResult.ok) {
          if (confirmedRealtime !== null) {
            if (HAS_WORD.test(liveResult.words)) {
              timings.fallback = false;
              return await this.polish(confirmedRealtime, attempt, true);
            }
          } else if (liveResult.words.trim()) {
            timings.fallback = true;
            return await this.polish(liveResult.words.trim(), attempt, false);
          }
          // Live finished cleanly without speech, so a realtime-only error
          // (such as a restricted key) does not turn silence into trouble.
          problem = null;
        } else {
          // Preserve a key problem if either stream reported one.
          problem =
            isKeyProblem(liveResult.code) || !problem || !isKeyProblem(problem)
              ? liveResult.code
              : problem;
        }
      }
      const recording = await stopped;
      this.check(attempt);
      if (!recording || this.silent) return { kind: "nothing" };
      if (problem && (check === "never" || isKeyProblem(problem)))
        return { kind: "trouble", code: problem };
      if (check === "never") return { kind: "nothing" };
      const outcome = await this.transcribe(recording, attempt);
      if (outcome.kind === "words") timings.fallback = true;
      return outcome;
    }

    let problem: string | null = null;
    if (live && check === "always") live.cancel();
    else if (live) {
      try {
        const words = await live.finish(
          check === "never" ? QUIET_ONLY_WAY_MS : QUIET_MS,
        );
        this.check(attempt);
        timings.mark("live");
        // The recording has served its purpose; no need to wait for a copy.
        if (words.trim()) return await this.polish(words.trim(), attempt);
      } catch (code) {
        this.check(attempt);
        timings.mark("live");
        problem = String(code);
      }
    }
    const recording = await stopped;
    this.check(attempt);
    // Silence doesn't need a second opinion.
    if (!recording || this.silent) return { kind: "nothing" };
    if (problem && (check === "never" || isKeyProblem(problem)))
      return { kind: "trouble", code: problem };
    if (check === "never") return { kind: "nothing" };
    return this.transcribe(recording, attempt);
  }

  private async transcribe(
    { wav }: Recording,
    attempt: number,
  ): Promise<Outcome> {
    const words = (await this.upload(wav, attempt)).trim();
    this.check(attempt);
    this.timings.mark("recording");
    return words ? this.polish(words, attempt) : { kind: "nothing" };
  }

  private async upload(wav: Blob, attempt: number): Promise<string> {
    const audio = new Uint8Array(await wav.arrayBuffer());
    this.check(attempt);
    const profile = await this.profile;
    const since = this.clock.now();
    for (;;) {
      this.check(attempt);
      try {
        const words: unknown = await within(
          this.clock,
          TRANSCRIPTION_PATIENCE,
          this.services.transcribe(audio, profile, this.id),
          "transcription_timeout",
        );
        this.check(attempt);
        if (
          typeof words !== "string" ||
          words.length > MAX_WORDS ||
          words.includes("\0")
        )
          throw "transcription_response_invalid";
        return words;
      } catch (code) {
        this.check(attempt);
        if (code === "transcription_empty") return "";
        const tryAgain =
          code === "transcription_busy" &&
          this.clock.now() - since < BUSY_PATIENCE;
        if (!tryAgain) throw code;
      }
      await pause(this.clock, BUSY_RETRY);
    }
  }

  private async polish(
    words: string,
    attempt: number,
    fromRealtime = false,
  ): Promise<Outcome> {
    this.check(attempt);
    const said = await this.services.personalize(words);
    this.check(attempt);
    const decision = decideCleanup(said);
    const needsTidy = fromRealtime
      ? decision.reason === "self_correction"
      : decision.run;
    if (!this.preferences.tidy || !needsTidy)
      return { kind: "words", text: said, original: null };
    const profile = await this.profile;
    this.check(attempt);
    let tidied = said;
    try {
      const result: unknown = await within(
        this.clock,
        TIDY_PATIENCE,
        this.services.tidy(said, profile),
        "cleanup_timeout",
      );
      this.check(attempt);
      if (usableTidying(result)) {
        tidied = result.trim();
        this.timings.tidied = true;
      }
    } catch {
      this.check(attempt);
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
