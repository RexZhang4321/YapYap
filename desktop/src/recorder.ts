// The microphone, one recording at a time. Sound stays in native memory; this
// side gets its loudness, live audio to pass on, and the finished WAV.
import { type Clock, pause, systemClock } from "./clock.ts";

export type CaptureEvent =
  | { type: "level"; rms: number }
  | { type: "ended"; reason?: "limit" }
  | { type: "flushed" };

export interface CaptureTransport {
  /** An empty name opens the system's default microphone. */
  start(
    microphone: string,
    receive: (event: CaptureEvent) => void,
  ): Promise<{ deviceName: string }>;
  stop(): Promise<{ frameCount: number; sampleRate: number }>;
  /** 24 kHz PCM16 recorded since the last call; `last` includes the remainder. */
  pullLive(last: boolean): Promise<Uint8Array>;
  wav(): Promise<Uint8Array>;
  release(): Promise<void>;
}

export interface Recording {
  wav: Blob;
  seconds: number;
  /** Loudness every 50 ms, as RMS from 0 to 1. */
  levels: readonly number[];
}

export interface Listener {
  level?(rms: number): void;
  audio?(pcm16: Uint8Array): void;
  /** Live audio could not be read, so what `audio` got has a gap. */
  gap?(code: string): void;
  /** The microphone went away, or the recording reached its longest length. */
  ended?(reason: "lost" | "limit"): void;
}

const FLUSH_PATIENCE = 1500;
const ignore = () => undefined;

function isWav(bytes: Uint8Array): boolean {
  return (
    bytes.byteLength > 44 &&
    [0x52, 0x49, 0x46, 0x46].every((byte, index) => bytes[index] === byte)
  );
}

function defer(): { promise: Promise<void>; resolve: () => void } {
  let resolve = () => {};
  const promise = new Promise<void>((yes) => {
    resolve = yes;
  });
  return { promise, resolve };
}

export class Take {
  /** The loudest 50 ms so far. */
  peak = 0;
  readonly levels: number[] = [];
  /** The microphone's name once it is on. Rejects with a code. */
  readonly opened: Promise<string>;
  private readonly handover = defer();
  private readonly released = defer();
  private readonly flushed = defer();
  private pulling: Promise<void> = Promise.resolve();
  private closing: Promise<Recording | null> | null = null;
  private closed = false;
  private broken = false;

  constructor(
    private readonly transport: CaptureTransport,
    private readonly clock: Clock,
    microphone: string,
    private readonly listener: Listener,
    before: Promise<void>,
  ) {
    const open = (name: string) =>
      transport.start(name, (event) => this.receive(event));
    this.opened = before
      .then(() => open(microphone))
      .catch((code: unknown) => {
        // The chosen microphone is unplugged: talking still works.
        if (microphone && code === "microphone_device_missing") return open("");
        throw code;
      })
      .then((started) => {
        // Sound from before this answer is already waiting in native memory.
        void this.pull(false);
        return started.deviceName;
      });
    // Not every caller waits for it; `stop` copes with a failure on its own.
    this.opened.catch(ignore);
  }

  /** Resolves when all live audio was passed on. */
  get handedOver(): Promise<void> {
    return this.handover.promise;
  }
  /** Resolves when the next recording can start. */
  get free(): Promise<void> {
    return this.released.promise;
  }

  /** Turns the microphone off. Null when nothing was recorded. */
  stop(): Promise<Recording | null> {
    this.closing ??= this.close(true);
    return this.closing;
  }

  /** Turns the microphone off and forgets what it heard. */
  cancel(): void {
    this.closing ??= this.close(false);
  }

  private receive(event: CaptureEvent) {
    if (event.type === "flushed") this.flushed.resolve();
    if (this.closed) return;
    if (event.type === "level" && Number.isFinite(event.rms)) {
      const rms = Math.max(0, event.rms);
      this.peak = Math.max(this.peak, rms);
      this.levels.push(rms);
      this.listener.level?.(rms);
      void this.pull(false);
    }
    if (event.type === "ended" && !this.closing)
      this.listener.ended?.(event.reason === "limit" ? "limit" : "lost");
  }

  private pull(last: boolean): Promise<void> {
    this.pulling = this.pulling.then(async () => {
      if (!this.listener.audio || this.closed || this.broken) return;
      try {
        const bytes = await this.transport.pullLive(last);
        if (bytes.byteLength > 0) this.listener.audio(bytes);
      } catch (code) {
        // The recording itself is complete; only the live words suffer.
        this.broken = true;
        this.listener.gap?.(String(code));
      }
    });
    return this.pulling;
  }

  private async close(keep: boolean): Promise<Recording | null> {
    try {
      try {
        await this.opened;
      } catch {
        return null;
      }
      const stats = await this.transport
        .stop()
        // A microphone that was unplugged can't stop, but its sound is there.
        .catch(() => ({ frameCount: 1, sampleRate: 0 }));
      await Promise.race([
        this.flushed.promise,
        pause(this.clock, FLUSH_PATIENCE),
      ]);
      if (!keep) return null;
      await this.pull(true);
      this.handover.resolve();
      if (stats.frameCount <= 0) return null;
      const wav = await this.transport.wav().catch(() => new Uint8Array());
      if (!isWav(wav)) return null;
      return {
        wav: new Blob([wav as Uint8Array<ArrayBuffer>], { type: "audio/wav" }),
        seconds:
          stats.sampleRate > 0
            ? stats.frameCount / stats.sampleRate
            : this.levels.length / 20,
        levels: this.levels,
      };
    } finally {
      this.closed = true;
      this.handover.resolve();
      await this.transport.release().catch(ignore);
      this.released.resolve();
    }
  }
}

export class Recorder {
  private free: Promise<void>;
  constructor(
    private readonly transport: CaptureTransport,
    private readonly clock: Clock = systemClock,
  ) {
    // Reloading the window leaves a recording open that nothing can finish.
    this.free = transport
      .stop()
      .catch(ignore)
      .then(() => transport.release())
      .catch(ignore);
  }

  /** Starts as soon as the previous recording is out of the way. */
  record(microphone: string, listener: Listener): Take {
    const take = new Take(
      this.transport,
      this.clock,
      microphone,
      listener,
      this.free,
    );
    this.free = take.free;
    return take;
  }
}
