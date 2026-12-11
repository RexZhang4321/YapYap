import { Channel, invoke } from "@tauri-apps/api/core";
import type { CapturedPcm } from "./audioCapture";

// Levels and lifecycle only. PCM stays in Rust; live upload and the WAV are slices.
type NativeEvent =
  | { type: "level"; rms: number }
  | { type: "ended"; reason?: "limit" }
  | { type: "flushed"; callbacks?: number };

type CaptureBytes = ArrayBuffer | Uint8Array | number[];

export interface NativeCaptureTransport {
  start(deviceName: string, onEvent: (event: NativeEvent) => void): Promise<{
    sampleRate: number;
    channelCount: number;
    deviceName: string;
  }>;
  stop(): Promise<{ callbacks: number; frameCount: number; sampleRate: number }>;
  pullLive(flush: boolean): Promise<CaptureBytes>;
  wav(): Promise<CaptureBytes>;
  release(): Promise<void>;
}

const tauriTransport: NativeCaptureTransport = {
  start: (deviceName, onEvent) =>
    invoke("start_native_capture", {
      deviceName: deviceName || null,
      events: new Channel<NativeEvent>(onEvent),
    }),
  stop: () => invoke("stop_native_capture"),
  pullLive: (flush) => invoke("take_native_live_audio", { flush }),
  wav: () => invoke("native_capture_wav"),
  release: () => invoke("clear_native_capture"),
};

// Native failures map to the DOMException names microphoneErrorMessage handles.
const errorNames: Record<string, string> = {
  microphone_denied: "NotAllowedError",
  microphone_device_missing: "OverconstrainedError",
  microphone_unavailable: "NotFoundError",
};

function nativeError(error: unknown): Error {
  const code = String(error);
  return new DOMException("The microphone could not be opened.", errorNames[code] ?? "NotReadableError");
}

function toBytes(value: CaptureBytes | undefined): Uint8Array<ArrayBufferLike> {
  if (value instanceof Uint8Array) return new Uint8Array(value);
  if (value instanceof ArrayBuffer) return new Uint8Array(value);
  if (Array.isArray(value)) return Uint8Array.from(value);
  return new Uint8Array();
}

function toArrayBuffer(bytes: Uint8Array<ArrayBufferLike>): ArrayBuffer {
  const copy = new ArrayBuffer(bytes.byteLength);
  new Uint8Array(copy).set(bytes);
  return copy;
}

function isWav(bytes: Uint8Array<ArrayBufferLike>): boolean {
  return bytes.byteLength > 44
    && bytes[0] === 0x52 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x46;
}

async function deviceLabel(deviceId: string): Promise<string> {
  if (!deviceId) return "";
  const devices = await navigator.mediaDevices?.enumerateDevices?.() ?? [];
  const device = devices.find((item) => item.kind === "audioinput" && item.deviceId === deviceId);
  if (!device?.label) throw new DOMException("The selected microphone is no longer available.", "OverconstrainedError");
  return device.label;
}

async function recoverLeftover(transport: NativeCaptureTransport): Promise<void> {
  await transport.stop().catch(() => undefined);
  await transport.release().catch(() => undefined);
}

export class NativePcmRecorder {
  private active = false;
  private acceptingPcm = false;
  private ended = false;
  private pendingFlush: (() => void) | null = null;
  private pulling: Promise<void> = Promise.resolve();
  private finishPromise: Promise<CapturedPcm> | null = null;
  private stopPending = false;
  private lastCaptured: CapturedPcm | null = null;
  private sampleRate = 0;
  private channelCount = 0;
  private deviceId = "";
  private deviceLabel = "";
  private startPending = false;
  private startGeneration = 0;
  private liveFailed = false;
  private released: Promise<void>;
  private readonly transport: NativeCaptureTransport;

  constructor(
    private readonly onUnexpectedStop: (recording: CapturedPcm, message: string) => void,
    private readonly onUnexpectedError: (message: string) => void,
    private readonly onInputLevel: (rms: number) => void,
    private readonly onLivePcm?: (bytes: Uint8Array) => void,
    transport?: NativeCaptureTransport,
    private readonly onLiveError: (code: string) => void = () => {},
  ) {
    // An explicit undefined still selects the app transport; only a fake skips recovery.
    this.transport = transport ?? tauriTransport;
    this.released = this.transport === tauriTransport ? recoverLeftover(this.transport) : Promise.resolve();
  }

  get isRecording(): boolean { return this.active; }
  get isStopping(): boolean { return this.stopPending; }
  get hasRecording(): boolean { return this.lastCaptured !== null; }
  get hasPlayableRecording(): boolean { return (this.lastCaptured?.frameCount ?? 0) > 0; }
  get activeDeviceId(): string { return this.deviceId; }

  async start(deviceId: string): Promise<string> {
    if (this.stopPending) throw new Error("Microphone capture is still stopping.");
    if (this.startPending) throw new Error("Microphone startup is still finishing.");
    this.startPending = true;
    const generation = ++this.startGeneration;
    try { return await this.startCapture(deviceId, generation); }
    finally { if (generation === this.startGeneration) this.startPending = false; }
  }

  cancelStartup() { this.startGeneration += 1; this.startPending = false; }

  private async startCapture(deviceId: string, generation: number): Promise<string> {
    try { await this.released; }
    catch (error) { throw nativeError(error); }
    if (generation !== this.startGeneration) throw new DOMException("Recording cancelled.", "AbortError");
    if (this.active) throw new Error("A microphone recording is already active.");
    if (this.lastCaptured) throw new Error("Clear the previous recording before starting another.");
    this.finishPromise = null;
    this.ended = false;
    this.liveFailed = false;
    this.sampleRate = 0;
    this.onInputLevel(0);

    const label = await deviceLabel(deviceId);
    if (generation !== this.startGeneration) throw new DOMException("Recording cancelled.", "AbortError");
    this.acceptingPcm = true;
    let started;
    try {
      started = await this.transport.start(label, (event) => this.receive(event, generation));
    } catch (error) {
      if (generation === this.startGeneration) this.acceptingPcm = false;
      throw nativeError(error);
    }
    if (generation !== this.startGeneration) {
      await this.releaseOpened();
      throw new DOMException("Recording cancelled.", "AbortError");
    }
    this.sampleRate = started.sampleRate;
    this.channelCount = started.channelCount;
    this.deviceId = deviceId;
    this.deviceLabel = started.deviceName || label || "System default microphone";
    this.active = true;
    // Samples captured before start() resolved are already in the Rust buffer.
    void this.requestPull(false);
    return `Recording from ${this.deviceLabel} at ${this.sampleRate.toLocaleString()} Hz.`;
  }

  private receive(event: NativeEvent, generation: number) {
    if (generation !== this.startGeneration) return;
    if (event.type === "level" && Number.isFinite(event.rms)) {
      if (!this.acceptingPcm) return;
      this.onInputLevel(Math.max(0, event.rms));
      void this.requestPull(false);
      return;
    }
    if (event.type === "flushed") {
      this.pendingFlush?.();
      return;
    }
    if (event.type === "ended") {
      if (!this.active) return;
      this.ended = true;
      const message = event.reason === "limit"
        ? "Recording stopped at the maximum length. The audio captured so far is retained in memory."
        : "The microphone disconnected. The audio captured so far is retained in memory.";
      void this.stop()
        .then((recording) => { if (generation === this.startGeneration) this.onUnexpectedStop(recording, message); })
        .catch((error: unknown) => {
          if (generation === this.startGeneration) this.onUnexpectedError(error instanceof Error ? error.message : String(error));
        });
    }
  }

  private requestPull(flush: boolean): Promise<void> {
    const run = this.pulling.then(() => this.pullOnce(flush));
    this.pulling = run.then(() => undefined, () => undefined);
    return run;
  }

  private async pullOnce(flush: boolean): Promise<void> {
    if (!this.acceptingPcm && !flush) return;
    let bytes: Uint8Array;
    try {
      bytes = toBytes(await this.transport.pullLive(flush));
    } catch (error) {
      const code = String(error);
      if (code === "live_audio_invalid" && !this.liveFailed) {
        this.liveFailed = true;
        this.onLiveError(code);
      }
      return;
    }
    if (bytes.byteLength > 0) {
      try { this.onLivePcm?.(bytes); } catch { /* Live preview cannot stop capture. */ }
    }
  }

  private releaseOpened(): Promise<void> {
    const release = this.transport.stop().catch(() => undefined).then(() => this.transport.release());
    this.released = release.then(() => undefined, () => undefined);
    return this.released;
  }

  stop(): Promise<CapturedPcm> {
    if (this.finishPromise) return this.finishPromise;
    if (!this.active) {
      if (this.lastCaptured) return Promise.resolve(this.lastCaptured);
      return Promise.reject(new Error("There is no active recording to stop."));
    }
    this.active = false;
    this.stopPending = true;
    this.finishPromise = (async () => {
      const flushed = new Promise<void>((resolve) => {
        const timeout = setTimeout(finish, 1500);
        function finish() { clearTimeout(timeout); resolve(); }
        this.pendingFlush = finish;
      });
      let stats = { callbacks: 0, frameCount: 0, sampleRate: this.sampleRate };
      let stopError: unknown;
      try { stats = { ...stats, ...await this.transport.stop() }; }
      catch (error) { stopError = error; this.pendingFlush?.(); }
      await flushed;
      this.pendingFlush = null;
      this.acceptingPcm = false;
      await this.requestPull(true);

      const frameCount = Number.isFinite(stats.frameCount) ? Math.max(0, Math.floor(stats.frameCount)) : 0;
      let wavBytes: Uint8Array<ArrayBufferLike> = new Uint8Array();
      if (frameCount > 0) {
        try { wavBytes = toBytes(await this.transport.wav()); }
        catch (error) { if (stopError === undefined) stopError = error; }
      }
      if (frameCount === 0 && stopError) throw nativeError(stopError);
      const sampleRate = Number.isFinite(stats.sampleRate) && stats.sampleRate > 0 ? stats.sampleRate : this.sampleRate;
      const recording: CapturedPcm = {
        samples: [],
        encodedWav: isWav(wavBytes) ? new Blob([toArrayBuffer(wavBytes)], { type: "audio/wav" }) : undefined,
        sampleRate,
        channelCount: 1,
        frameCount,
        deviceId: this.deviceId,
        deviceLabel: this.deviceLabel,
        durationSeconds: sampleRate > 0 ? frameCount / sampleRate : 0,
        audioContextState: "not used (native capture)",
        trackState: this.ended ? "ended" : "live",
        trackMuted: false,
        workletProcessCalls: Number.isFinite(stats.callbacks) ? stats.callbacks : 0,
        workletInputChannels: this.channelCount,
      };
      this.lastCaptured = recording;
      return recording;
    })().finally(() => { this.stopPending = false; });
    return this.finishPromise;
  }

  clear(): void {
    if (this.stopPending) throw new Error("Wait for microphone capture to stop before clearing it.");
    if (this.active) throw new Error("Stop the recording before clearing it.");
    this.lastCaptured = null;
    this.finishPromise = null;
    this.acceptingPcm = false;
    this.pendingFlush = null;
    this.sampleRate = 0;
    this.channelCount = 0;
    this.deviceId = "";
    this.deviceLabel = "";
    this.liveFailed = false;
    this.onInputLevel(0);
    this.released = this.transport.release().then(() => undefined, () => undefined);
  }
}
