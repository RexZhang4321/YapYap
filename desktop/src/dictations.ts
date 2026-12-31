// All dictations: starting and stopping them with the shortcut, putting their
// words where they belong, and keeping what couldn't be finished.
import { type Clock, pause, within } from "./clock.ts";
import { Dictation, type Outcome, type WordServices } from "./dictation.ts";
import {
  endedNotice,
  keptNotice,
  microphoneNotice,
  type Notice,
  refusedNotice,
} from "./messages.ts";
import type { Preferences } from "./preferences.ts";
import type { Recorder } from "./recorder.ts";
import type { Timings } from "./timings.ts";

export interface PasteResult {
  pasteAttempted: boolean;
  pasteSent: boolean;
  message: string;
}

export interface DictationServices extends WordServices {
  /** Remembers where the cursor is. `again` insists after a refusal there. */
  rememberPlace(id: string, again: boolean): Promise<void>;
  forgetPlace(id: string): Promise<void>;
  /** Drops on-screen words held in native memory for this dictation. */
  forgetScreenWords(id: string): Promise<void>;
  paste(id: string, text: string): Promise<PasteResult>;
  /** Learns if the user corrects these words soon. */
  watchCorrections(text: string): Promise<void>;
  /** Whether quitting now would lose something. */
  setUnfinishedWork(active: boolean): Promise<void>;
}

/** The rest of the app, as far as dictations are concerned. */
export interface Surroundings {
  preferences(): Readonly<Preferences>;
  /** Why dictation can't start right now. */
  obstacle(): Notice | null;
  /** Looks again, in case the user just fixed the obstacle. */
  recheck(): Promise<void>;
  /** The microphone is needed for a dictation. */
  starting(): void;
  level(rms: number): void;
  /** Types into YapYap itself. False when another app is in front. */
  typeHere(text: string): boolean;
  /** OpenAI returned words. */
  worked(): void;
  /** Words landed where the user can see them. */
  placed(): void;
  problem(code: string): void;
  /** For the event list in Settings. Never contains what was said. */
  log(event: string): void;
  changed(): void;
}

export interface Entry {
  readonly id: string;
  readonly at: number;
  readonly text: string;
  /** What was said, when tidying changed it. */
  readonly original: string | null;
  /** The words reached a text box. */
  placed: boolean;
  copied: boolean;
}

export interface Kept {
  readonly dictation: Dictation;
  readonly code: string;
}

/** A shorter press is a tap, not talking. */
export const TAP_MS = 350;
export const DONE_MS = 760;
export const STILL_WORKING_MS = 1000;
/** Afterwards Esc belongs to other apps again. */
export const ESCAPE_MS = 3000;
/** Then the window offers to stop waiting. */
export const STALLED_MS = 12_000;
const TURN_PATIENCE = 4000;
const PLACE_PATIENCE = 5000;
const PASTE_PATIENCE = 15_000;
/** Longer recordings without words are worth keeping. */
const WORTH_KEEPING_S = 5;
const MAX_ENTRIES = 10;
const MAX_RECENT = 5;
/** Unpasted words older than this don't hold up quitting. */
const UNFINISHED_MS = 10 * 60_000;
const SELF = "insertion_self_focused";

const ignore = () => undefined;

export class Dictations {
  /** Being recorded or turned into words, oldest first. */
  readonly active: Dictation[] = [];
  /** Recordings that wait for the user, oldest first. */
  kept: Kept[] = [];
  /** Recent words, newest first. */
  entries: Entry[] = [];
  notice: Notice | null = null;
  /** The last dictation that was pasted. */
  last: Timings | null = null;
  /** The newest pasted dictations since YapYap opened (timings only). */
  recent: Timings[] = [];
  /** When the overlay may stop showing the tick. */
  doneUntil = 0;
  /** Kept recordings that are being tried again. */
  retrying = false;
  /** Words that are being pasted once more. */
  pastingAgain = false;

  private held = false;
  private noticeAt = 0;
  private retryStartedAt = 0;
  /** When a recording last stopped by itself. */
  private stoppedItselfAt = -Infinity;
  private noticeTimer = ignore as () => void;
  private unfinished = false;
  private unfinishedTimer: (() => void) | null = null;
  private readonly places = new Map<string, Promise<string | null>>();
  private readonly settled = new Map<string, Promise<void>>();
  /** What to say about recordings that stopped by themselves. */
  private readonly endings = new Map<string, Notice>();

  constructor(
    private readonly services: DictationServices,
    private readonly recorder: Recorder,
    private readonly around: Surroundings,
    readonly clock: Clock,
  ) {}

  get recording(): Dictation | null {
    return this.active.find((item) => item.phase === "recording") ?? null;
  }

  /** The newest dictation being turned into words. */
  get processing(): Dictation | null {
    return (
      this.active.filter((item) => item.phase !== "recording").at(-1) ?? null
    );
  }

  /** The kept recording currently being tried again. */
  private get retryingNow(): Dictation | null {
    if (!this.retrying) return null;
    return (
      this.kept.find((item) => item.dictation.phase === "processing")
        ?.dictation ?? null
    );
  }

  /** What Esc would cancel. */
  get cancellable(): Dictation | null {
    const { recording, processing, retryingNow } = this;
    if (recording) return recording;
    if (processing && this.waited(processing) < ESCAPE_MS) return processing;
    return retryingNow && this.clock.now() - this.retryStartedAt < ESCAPE_MS
      ? retryingNow
      : null;
  }

  /** Everything that has waited long enough to offer Stop waiting. */
  private get stalledItems(): Dictation[] {
    const stalled = this.active.filter(
      (item) => item.phase === "processing" && this.waited(item) >= STALLED_MS,
    );
    if (
      this.retryingNow &&
      this.clock.now() - this.retryStartedAt >= STALLED_MS
    )
      stalled.push(this.retryingNow);
    return stalled;
  }

  /** Processing takes long enough to offer a way out. */
  get stalled(): boolean {
    return this.stalledItems.length > 0;
  }

  /** What to say while a recording that stopped by itself is on its way. */
  get cutShort(): Notice | null {
    const { recording, processing } = this;
    if (recording || !processing) return null;
    const ending = this.endings.get(processing.id);
    if (!ending) return null;
    if (this.held)
      return { ...ending, hint: "Let go to paste what YapYap heard." };
    return this.waited(processing) < STILL_WORKING_MS ? ending : null;
  }

  waited(dictation: Dictation): number {
    return this.clock.now() - dictation.awaitedSince;
  }

  // ---- The shortcut ----

  press(): void {
    const { recording } = this;
    if (this.around.preferences().talk === "tap") {
      if (recording) void this.finish(recording);
      else if (this.notice?.again) void this.pasteAgain(this.notice.again);
      // Someone pressing to stop just after it stopped by itself isn't starting.
      else if (this.clock.now() - this.stoppedItselfAt > 1500)
        void this.begin();
      return;
    }
    this.held = true;
    // Letting go was missed, for example because the computer was locked.
    if (recording) void this.finish(recording);
    void this.begin();
  }

  release(): void {
    const { recording, processing } = this;
    if (this.held && this.cutShort && processing) {
      processing.awaitedSince = this.clock.now();
      this.watch();
    }
    this.held = false;
    if (!recording) this.around.changed();
    if (!recording || this.around.preferences().talk === "tap") return;
    if (this.clock.now() - recording.pressedAt >= TAP_MS) {
      void this.finish(recording);
      return;
    }
    const again = this.notice?.again;
    this.drop(recording);
    if (again) void this.pasteAgain(again);
    else
      this.show({
        text: "Keep holding while you talk.",
        hint: "Let go when you're done.",
        tone: "quiet",
        ms: 2500,
      });
  }

  /** Finishes what is being recorded, however it was started. */
  stopRecording(): void {
    if (this.recording) void this.finish(this.recording);
  }

  /** Esc. Returns false when there is nothing to cancel. */
  cancel(): boolean {
    const target = this.cancellable;
    if (!target) return false;
    this.around.log("Cancelled");
    if (this.active.includes(target)) this.drop(target);
    else {
      void target.stopWaiting();
      this.around.changed();
    }
    return true;
  }

  private async begin(): Promise<void> {
    if (this.around.obstacle()) {
      await this.around.recheck();
      const obstacle = this.around.obstacle();
      if (obstacle) {
        this.show(obstacle);
        return;
      }
      const talk = this.around.preferences().talk;
      if (this.recording || (talk === "hold" && !this.held)) return;
    }
    this.around.starting();
    const dictation: Dictation = new Dictation(
      this.services,
      this.recorder,
      this.around.preferences(),
      this.clock,
      {
        changed: () => this.around.changed(),
        level: (rms) => {
          if (dictation.phase === "recording") this.around.level(rms);
        },
        ended: (reason) => {
          if (dictation.phase !== "recording") return;
          this.stoppedItselfAt = this.clock.now();
          const minutes = Math.round(dictation.take.levels.length / 20 / 60);
          this.endings.set(dictation.id, endedNotice(reason, minutes));
          void this.finish(dictation);
        },
      },
    );
    this.active.push(dictation);
    this.places.set(dictation.id, this.remember(dictation.id, false));
    this.around.log("Listening");
    this.later(TAP_MS);
    this.around.changed();
    dictation.take.opened.then(
      () => {
        const ms = Math.round(this.clock.now() - dictation.pressedAt);
        this.around.log(`Microphone on after ${ms} ms`);
      },
      (code: unknown) => {
        // Cancelled meanwhile: nobody is waiting for this microphone.
        if (dictation.phase === "over") return;
        this.around.problem(String(code));
        this.drop(dictation);
        this.show(microphoneNotice(String(code)));
      },
    );
  }

  // ---- From recording to words ----

  private finish(dictation: Dictation): Promise<void> {
    const work = (async () => {
      const outcome = dictation.finish();
      this.logFinish(dictation);
      this.around.changed();
      this.watch();
      await this.settle(dictation, await outcome);
    })();
    this.settled.set(dictation.id, work);
    return work.finally(() => {
      this.settled.delete(dictation.id);
      this.remove(dictation);
      if (!this.kept.some((item) => item.dictation === dictation))
        this.forgetScreenWords(dictation);
      this.around.changed();
    });
  }

  /** Looks again whenever a wait gets long enough to matter. */
  private watch() {
    for (const ms of [STILL_WORKING_MS, ESCAPE_MS, STALLED_MS]) this.later(ms);
  }

  private async settle(dictation: Dictation, outcome: Outcome): Promise<void> {
    const ending = this.endings.get(dictation.id);
    switch (outcome.kind) {
      case "cancelled":
        return;
      case "trouble":
        if (!dictation.recording) return this.nothing(dictation);
        this.keep(dictation, outcome.code);
        this.show(keptNotice(outcome.code));
        return;
      case "nothing":
        this.nothing(dictation);
        return;
      case "words": {
        this.around.worked();
        const entry = this.enter(dictation, outcome);
        // New words replace an older message. One that came up while they were
        // being said hasn't been seen yet.
        if (this.noticeAt < dictation.pressedAt) this.clearNotice();
        await this.turn(dictation);
        // After Esc they stay in the list, and nothing is pasted.
        if (this.active.includes(dictation)) await this.place(dictation, entry);
        if (ending && entry.placed) this.show(ending);
      }
    }
  }

  private nothing(dictation: Dictation) {
    const { recording, take } = dictation;
    const again = this.notice?.again;
    const ending = this.endings.get(dictation.id);
    this.around.log(
      `Nothing heard, loudest ${(20 * Math.log10(take.peak || 1e-6)).toFixed(0)} dB`,
    );
    if (again && dictation.silent) {
      // They held the keys a little long to paste the words that were left.
      void this.pasteAgain(again);
    } else if (recording && recording.seconds >= WORTH_KEEPING_S) {
      this.keep(dictation, "transcription_empty");
      this.show(keptNotice("transcription_empty"));
    } else if (ending) {
      this.show({ ...ending, hint: "Check it, then try again." });
    } else if (take.peak < 0.0002 && take.levels.length >= 20) {
      this.show({
        text: "Your microphone is silent.",
        hint: "Is it muted?",
        tone: "warn",
        ms: 4000,
      });
    } else {
      this.show({
        text: "Didn't catch that. Try again.",
        tone: "quiet",
        ms: 1500,
      });
    }
  }

  private keep(dictation: Dictation, code: string) {
    this.around.log(`Kept the recording: ${code}`);
    this.around.problem(code);
    this.kept = [...this.kept, { dictation, code }];
  }

  /** Tries all kept recordings again, oldest first. */
  async retry(): Promise<void> {
    if (this.retrying || this.kept.length === 0) return;
    this.retrying = true;
    this.retryStartedAt = this.clock.now();
    // What went wrong is being dealt with. Words that wait stay on offer.
    if (!this.notice?.again) this.clearNotice();
    this.around.log("Trying again");
    this.later(ESCAPE_MS);
    this.later(STALLED_MS);
    let finished: Entry | null = null;
    const batch = [...this.kept];
    for (let index = 0; index < batch.length; index++) {
      const item = batch[index];
      // Thrown away before its turn.
      if (!this.kept.includes(item)) continue;
      const { dictation } = item;
      const outcome = dictation.again(dictation.recording!);
      this.around.changed();
      const result = await outcome;
      // Thrown away while it was being tried.
      if (!this.kept.includes(item)) continue;
      if (result.kind === "words") {
        this.around.worked();
        finished = this.enter(dictation, result);
        this.kept = this.kept.filter((other) => other !== item);
        this.forgetScreenWords(dictation);
      } else {
        const code =
          result.kind === "trouble" ? result.code : "transcription_empty";
        this.around.log(`Kept the recording: ${code}`);
        this.around.problem(code);
        const remaining =
          code === "stopped" ? new Set(batch.slice(index)) : null;
        this.kept = this.kept.map((other) =>
          other === item || remaining?.has(other)
            ? { dictation: other.dictation, code }
            : other,
        );
        // The others would run into the same thing.
        if (result.kind === "trouble") break;
      }
    }
    this.retrying = false;
    if (finished)
      this.show({
        text: "Your words are ready.",
        hint: "Click a text box, then press",
        keys: true,
        tone: "voice",
        ms: 15_000,
        again: finished.id,
      });
    this.around.changed();
  }

  /** Gives up on slow answers, but keeps their recordings. */
  stopWaiting(): void {
    for (const item of this.stalledItems) void item.stopWaiting();
  }

  discard(dictation: Dictation): void {
    this.kept = this.kept.filter((item) => item.dictation !== dictation);
    this.remove(dictation);
    this.forgetScreenWords(dictation);
    dictation.cancel();
    this.around.log("Recording discarded");
    this.around.changed();
  }

  // ---- From words to their place ----

  private enter(
    dictation: Dictation,
    { text, original }: { text: string; original: string | null },
  ): Entry {
    const { id, at } = dictation;
    const entry = { id, at, text, original, placed: false, copied: false };
    this.entries = [entry, ...this.entries]
      .sort((a, b) => b.at - a.at)
      .slice(0, MAX_ENTRIES);
    return entry;
  }

  /** Earlier words go first, unless they take too long. */
  private async turn(dictation: Dictation): Promise<void> {
    await this.keysUp();
    const earlier = this.active
      .slice(0, this.active.indexOf(dictation))
      .map((item) => this.settled.get(item.id))
      .filter((work) => work !== undefined);
    if (earlier.length > 0)
      await Promise.race([
        Promise.allSettled(earlier),
        pause(this.clock, TURN_PATIENCE),
      ]);
    await this.keysUp();
    dictation.timings.skip();
  }

  /** Keys that are still held would get mixed up with the paste's. */
  private async keysUp(): Promise<void> {
    while (this.held && (this.recording || this.cutShort))
      await pause(this.clock, 20);
  }

  private async place(dictation: Dictation, entry: Entry): Promise<void> {
    if (!this.active.includes(dictation)) return;
    let refusal = (await this.places.get(dictation.id)) ?? null;
    if (!this.active.includes(dictation)) return;
    // There was no good place when they started. There may be one by now.
    if (refusal !== null && !this.typedHere(refusal, entry)) {
      refusal = await this.remember(dictation.id, false);
      if (!this.active.includes(dictation)) return;
    }
    if (refusal === null) {
      if (!this.active.includes(dictation)) return;
      refusal = await this.paste(entry);
    }
    if (
      entry.placed ||
      (this.active.includes(dictation) && this.typedHere(refusal, entry))
    ) {
      dictation.timings.mark("pasting");
      dictation.timings.finish();
      this.last = dictation.timings;
      this.recent = [dictation.timings, ...this.recent].slice(0, MAX_RECENT);
      this.around.log(
        `Pasted ${Math.round(this.last.total ?? 0)} ms after letting go`,
      );
      this.done();
    } else if (refusal && this.active.includes(dictation))
      this.refused(entry, refusal);
  }

  /** YapYap itself was in front when this dictation started, and still is. */
  private typedHere(refusal: string | null, entry: Entry): boolean {
    if (entry.placed) return true;
    if (refusal === SELF && this.around.typeHere(entry.text))
      entry.placed = true;
    return entry.placed;
  }

  private async remember(id: string, again: boolean): Promise<string | null> {
    try {
      await within(
        this.clock,
        PLACE_PATIENCE,
        this.services.rememberPlace(id, again),
        "insertion_state_unavailable",
      );
      return null;
    } catch (code) {
      return String(code);
    }
  }

  /** Returns why the words weren't pasted, or null. */
  private async paste(entry: Entry): Promise<string | null> {
    try {
      const result = await within(
        this.clock,
        PASTE_PATIENCE,
        this.services.paste(entry.id, entry.text),
        "insertion_paste_uncertain",
      );
      if (!result.pasteSent) return result.message;
      entry.placed = true;
      void this.services.watchCorrections(entry.text).catch(ignore);
      if (result.message === "insertion_pasted_clipboard_lost")
        this.show({
          text: "Pasted.",
          hint: "What you'd copied couldn't be put back.",
          tone: "quiet",
          ms: 4000,
        });
      return null;
    } catch (code) {
      return String(code);
    }
  }

  /** Pastes words that are still in the list where the cursor is now. */
  private async pasteAgain(id: string): Promise<void> {
    const entry = this.entries.find((item) => item.id === id);
    this.clearNotice();
    if (!entry || this.pastingAgain) return;
    this.pastingAgain = true;
    this.around.changed();
    let refusal = await this.remember(id, true);
    if (!this.entries.includes(entry)) {
      this.pastingAgain = false;
      this.around.changed();
      return;
    }
    if (refusal === null) refusal = await this.paste(entry);
    else this.typedHere(refusal, entry);
    this.pastingAgain = false;
    if (entry.placed) {
      this.around.log("Pasted after asking again");
      this.done();
    } else if (refusal && this.entries.includes(entry))
      this.refused(entry, refusal);
    this.around.changed();
  }

  private refused(entry: Entry, code: string) {
    this.around.log(`Not pasted: ${code}`);
    this.around.problem(code);
    this.show(refusedNotice(code, entry.id));
  }

  private done() {
    this.around.placed();
    this.doneUntil = this.clock.now() + DONE_MS;
    this.later(DONE_MS);
    this.around.changed();
  }

  markCopied(entry: Entry): void {
    entry.copied = true;
    this.around.changed();
  }

  // ---- Notices ----

  show(notice: Notice): void {
    this.noticeTimer();
    this.notice = notice;
    this.noticeAt = this.clock.now();
    this.noticeTimer = this.clock.after(notice.ms, () => {
      this.notice = null;
      this.around.changed();
    });
    this.around.changed();
  }

  private clearNotice() {
    this.noticeTimer();
    this.notice = null;
  }

  // ---- Bookkeeping ----

  private drop(dictation: Dictation) {
    dictation.cancel();
    this.remove(dictation);
    this.forgetScreenWords(dictation);
    this.around.changed();
  }

  private forgetScreenWords(dictation: Dictation) {
    void this.services.forgetScreenWords(dictation.id).catch(ignore);
  }

  private remove(dictation: Dictation) {
    const index = this.active.indexOf(dictation);
    if (index >= 0) this.active.splice(index, 1);
    this.places.delete(dictation.id);
    this.endings.delete(dictation.id);
    void this.services.forgetPlace(dictation.id).catch(ignore);
  }

  /** Something may look different after this long. */
  private later(ms: number) {
    this.clock.after(ms + 1, () => this.around.changed());
  }

  private logFinish(dictation: Dictation) {
    const seconds = (this.clock.now() - dictation.pressedAt) / 1000;
    const { connected, warm, firstWords } =
      dictation.live?.startup ?? dictation.realtime?.startup ?? {};
    const live = [
      typeof connected === "number" &&
        `connected after ${connected} ms${warm ? ", kept ready" : ""}`,
      typeof firstWords === "number" && `first words after ${firstWords} ms`,
    ].filter(Boolean);
    this.around.log(
      `Stopped after ${seconds.toFixed(1)} s${live.length > 0 ? `; ${live.join("; ")}` : ""}`,
    );
  }

  /** Tells native code whether quitting now would lose something. */
  reportUnfinishedWork(): void {
    const now = Date.now();
    const loose = this.entries.some(
      (entry) =>
        !entry.placed && !entry.copied && now - entry.at < UNFINISHED_MS,
    );
    const unfinished = this.active.length > 0 || this.kept.length > 0 || loose;
    if (loose)
      this.unfinishedTimer ??= this.clock.after(30_000, () => {
        this.unfinishedTimer = null;
        this.reportUnfinishedWork();
      });
    if (unfinished === this.unfinished) return;
    this.unfinished = unfinished;
    void this.services.setUnfinishedWork(unfinished).catch(ignore);
  }
}
