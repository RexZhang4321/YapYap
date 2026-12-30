// The words of one dictation while it is being spoken, over one connection.
import { type Clock, systemClock } from "./clock.ts";
import type { Engine } from "./preferences.ts";

export interface LiveEvent {
  streamId: string;
  kind: "ready" | "delta" | "completed" | "error" | "closed";
  itemId?: string;
  text?: string;
  code?: string;
  /** On "ready": whether a connection was already waiting. */
  warm?: boolean;
}

export interface StreamingSTT {
  start(
    id: string,
    receive: (event: LiveEvent) => void,
    profile: string,
    engine: Engine,
    sessionId?: string,
  ): Promise<void>;
  append(id: string, audio: Uint8Array): Promise<void>;
  finish(id: string): Promise<void>;
  cancel(id: string): Promise<void>;
  /** Keep connections ready for the next dictation, or stop doing so. */
  prewarm(engines: readonly Engine[]): Promise<void>;
}

export const MAX_LIVE_QUEUE_BYTES = 192_000; // Four seconds of 24 kHz PCM16.
const MAX_CHUNK_BYTES = 9_600;
const MAX_TEXT = 512 * 1024;

export type LiveState =
  | "connecting"
  | "listening"
  | "finishing"
  | "completed"
  | "failed"
  | "cancelled";

/** Milliseconds since the shortcut was pressed. They never leave this computer. */
export interface LiveStartup {
  connected: number | null;
  warm: boolean | null;
  firstWords: number | null;
}

export class LiveTranscription {
  state: LiveState = "connecting";
  /** What was understood so far. It can still change until `finish` returns it. */
  text = "";
  errorCode: string | null = null;
  readonly startup: LiveStartup = {
    connected: null,
    warm: null,
    firstWords: null,
  };
  private readonly id: string;
  private readonly began: number;
  private opened = false;
  private readonly started: Promise<void>;
  private readonly items = new Map<string, { text: string; done: boolean }>();
  private queue: Uint8Array[] = [];
  private queuedBytes = 0;
  private sending: Promise<void> | null = null;
  private quiet: { ms: number; cancel: () => void } | null = null;
  private settle: { done: () => void; failed: (code: string) => void } | null =
    null;

  constructor(
    private readonly provider: StreamingSTT,
    private readonly changed: () => void,
    private readonly clock: Clock = systemClock,
    profile: Promise<string> = Promise.resolve("general"),
    readonly engine: Engine = "today",
    newId: () => string = () => crypto.randomUUID(),
    private readonly sessionId?: string,
  ) {
    this.id = newId();
    this.began = clock.now();
    this.started = profile
      .catch(() => "general")
      .then((kind) => {
        if (this.over) return;
        this.opened = true;
        return provider.start(
          this.id,
          (event) => this.receive(event),
          kind,
          this.engine,
          this.sessionId,
        );
      })
      .catch((code: unknown) => this.fail(String(code)));
  }

  get over(): boolean {
    return (
      this.state === "completed" ||
      this.state === "failed" ||
      this.state === "cancelled"
    );
  }

  push(pcm16: Uint8Array): void {
    if (this.over || this.state === "finishing") return;
    if (this.queuedBytes + pcm16.byteLength > MAX_LIVE_QUEUE_BYTES) {
      this.fail("live_backlog");
      return;
    }
    for (let from = 0; from < pcm16.length; from += MAX_CHUNK_BYTES) {
      const chunk = pcm16.slice(from, from + MAX_CHUNK_BYTES);
      this.queue.push(chunk);
      this.queuedBytes += chunk.length;
    }
    void this.send();
  }

  /**
   * The final words, once all audio is in. Rejects with a code when they would
   * be incomplete, or when nothing arrives for `quietMs`.
   */
  async finish(quietMs: number): Promise<string> {
    if (!this.over) {
      const settled = new Promise<void>((done, failed) => {
        this.settle = { done, failed };
      });
      this.state = "finishing";
      this.quiet = { ms: quietMs, cancel: () => {} };
      this.listenForQuiet();
      void this.send().then(() => {
        if (this.over) return;
        this.listenForQuiet();
        this.provider
          .finish(this.id)
          .catch((code: unknown) => this.fail(String(code)));
      });
      await settled;
    }
    if (this.state !== "completed") throw this.errorCode ?? "live_cancelled";
    if ([...this.items.values()].some((item) => !item.done))
      throw "live_incomplete";
    return this.text;
  }

  /** The audio it was given has a gap, so its words can't be trusted. */
  fail(code: string): void {
    if (this.over) return;
    this.errorCode = code;
    this.end("failed");
    this.changed();
  }

  cancel(): void {
    if (!this.over) this.end("cancelled");
  }

  private end(state: "completed" | "failed" | "cancelled") {
    this.state = state;
    this.queue = [];
    this.queuedBytes = 0;
    this.quiet?.cancel();
    this.quiet = null;
    if (state === "completed") this.settle?.done();
    else {
      this.settle?.failed(this.errorCode ?? "live_cancelled");
      // The connection may still be opening; it can only be closed after that.
      void this.started
        .then(() => {
          if (this.opened) return this.provider.cancel(this.id);
        })
        .catch(() => undefined);
    }
  }

  private listenForQuiet() {
    if (!this.quiet) return;
    this.quiet.cancel();
    this.quiet.cancel = this.clock.after(this.quiet.ms, () =>
      this.fail("live_timeout"),
    );
  }

  /** Resolves once everything pushed so far, and meanwhile, was handed over. */
  private send(): Promise<void> {
    this.sending ??= this.drain()
      .catch((code: unknown) => this.fail(String(code)))
      .then(() => {
        this.sending = null;
        if (this.queue.length > 0) return this.send();
      });
    return this.sending;
  }

  private async drain() {
    await this.started;
    while (this.queue.length > 0) {
      const chunk = this.queue.shift()!;
      this.queuedBytes -= chunk.length;
      await this.provider.append(this.id, chunk);
    }
  }

  private receive(event: LiveEvent): void {
    if (this.over || event.streamId !== this.id) return;
    if (event.kind === "delta" && !event.text) return;
    this.listenForQuiet();
    const elapsed = Math.round(this.clock.now() - this.began);
    if (event.kind === "error") {
      this.fail(event.code ?? "live_disconnected");
      return;
    }
    if (event.kind === "ready") {
      if (this.state === "connecting") this.state = "listening";
      this.startup.connected ??= elapsed;
      this.startup.warm ??= event.warm ?? null;
    } else if (event.kind === "closed") {
      if (this.state === "finishing") this.end("completed");
      else this.fail("live_disconnected");
    } else if (event.itemId && typeof event.text === "string") {
      const item = this.items.get(event.itemId) ?? { text: "", done: false };
      if (item.done) return;
      item.done = event.kind === "completed";
      item.text = item.done ? event.text : item.text + event.text;
      this.items.set(event.itemId, item);
      this.text = [...this.items.values()].map((part) => part.text).join("\n");
      if (this.text.length > MAX_TEXT) {
        this.text = this.text.slice(0, MAX_TEXT);
        this.fail("live_response_too_large");
        return;
      }
      if (this.text.trim()) this.startup.firstWords ??= elapsed;
    }
    this.changed();
  }
}
