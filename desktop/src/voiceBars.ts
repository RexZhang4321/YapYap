// The five bars of YapYap's icon, moving with a voice.
export type BarsMode = "rest" | "listen" | "work";

/** 0 for a quiet room (-55 dB), 1 for a firm voice (-15 dB). */
export function loudness(rms: number): number {
  const decibels = 20 * Math.log10(Math.max(rms, 1e-6));
  return Math.min(1, Math.max(0, (decibels + 55) / 40));
}

export interface BarsShape {
  count: number;
  /** The tallest a bar can be, in pixels. */
  height: number;
  /** High in the middle like the icon, instead of an even line. */
  bell: boolean;
}

const REST = 3;
/** A little life shows that the microphone is on, even in silence. */
const QUIET = 0.12;
const FRAME = 1000 / 60;
const ICON = [1, 0.64, 0.36];

const moving = new Set<VoiceBars>();
let frame = 0;
let before = 0;

function step(now: number) {
  // Smoothing is tuned for 60 frames a second; faster screens take smaller steps.
  const frames = Math.min(4, (now - before) / FRAME || 1);
  before = now;
  for (const bars of moving) if (!bars.step(now, frames)) moving.delete(bars);
  frame = moving.size > 0 ? requestAnimationFrame(step) : 0;
}

export class VoiceBars {
  /** Show only the middle five, as in the icon. */
  compact = false;
  private readonly bars: HTMLElement[];
  private readonly iconic: number[];
  private readonly wide: number[];
  private readonly roll: number[];
  private readonly due: number[];
  private readonly heights: number[];
  private readonly reach: number;
  private mode: BarsMode = "rest";
  private level = 0;
  private aim = 0;

  constructor(
    element: HTMLElement,
    private readonly shape: BarsShape,
    private readonly calm = matchMedia("(prefers-reduced-motion: reduce)"),
  ) {
    const middle = (shape.count - 1) / 2;
    const distance = Array.from({ length: shape.count }, (_, index) =>
      Math.abs(index - middle),
    );
    // Rolls average well below 1, so the tallest bars may aim past the top.
    this.reach = shape.height * 1.12;
    this.iconic = distance.map((d) => (d < 3 ? ICON[d] : 0.5 - d * 0.035));
    this.wide = distance.map((d) => 1 - 0.72 * (d / (middle || 1)) ** 2);
    this.roll = distance.map(() => Math.random());
    this.due = distance.map(() => 0);
    this.heights = distance.map(() => REST);
    this.bars = distance.map((d) => {
      const bar = document.createElement("i");
      if (shape.bell && d > 2) bar.className = "outer";
      return bar;
    });
    element.replaceChildren(...this.bars);
  }

  /** The latest loudness, as RMS. */
  hear(rms: number): void {
    const heard = loudness(rms);
    if (!this.calm.matches) {
      this.aim = Math.max(this.aim, heard);
      return;
    }
    if (this.mode !== "listen") return;
    this.level += (heard - this.level) * (heard > this.level ? 0.8 : 0.35);
    this.still();
  }

  set(mode: BarsMode): void {
    if (mode === this.mode) return;
    this.mode = mode;
    if (this.calm.matches) {
      moving.delete(this);
      this.level = 0;
      this.still();
      return;
    }
    moving.add(this);
    if (!frame) {
      before = performance.now();
      frame = requestAnimationFrame(step);
    }
  }

  dispose(): void {
    moving.delete(this);
  }

  /** With animations off, the bars only show how loud the voice is. */
  private still() {
    const tall = { rest: 0, work: 0.5, listen: Math.max(this.level, QUIET) };
    this.bars.forEach((bar, index) => {
      const height =
        REST + this.reach * tall[this.mode] * this.shapeOf(index, 0);
      bar.style.height = `${Math.min(height, this.shape.height).toFixed(2)}px`;
    });
  }

  private shapeOf(index: number, now: number): number {
    if (this.shape.bell)
      return this.compact ? this.iconic[index] : this.wide[index];
    return 0.45 + 0.55 * Math.abs(Math.sin(index * 0.21 + now / 700));
  }

  /** Moves the bars on. Returns false once they are flat and stay so. */
  step(now: number, frames: number): boolean {
    const ease = (rate: number) => 1 - (1 - rate) ** frames;
    this.level +=
      (this.aim - this.level) * ease(this.aim > this.level ? 0.4 : 0.14);
    this.aim *= 0.93 ** frames;
    if (this.mode === "listen") this.aim = Math.max(this.aim, QUIET);
    let busy = this.mode !== "rest";
    this.bars.forEach((bar, index) => {
      if (now > this.due[index]) {
        this.roll[index] = 0.3 + 0.7 * Math.random();
        this.due[index] = now + 70 + Math.random() * 90;
      }
      let target = REST;
      if (this.mode === "listen")
        target +=
          this.reach * this.level * this.shapeOf(index, now) * this.roll[index];
      if (this.mode === "work")
        target +=
          this.reach * 0.36 * Math.max(0, Math.sin(now / 95 - index * 0.75));
      const height =
        this.heights[index] + (target - this.heights[index]) * ease(0.34);
      this.heights[index] = height;
      bar.style.height = `${Math.min(height, this.shape.height).toFixed(2)}px`;
      if (Math.abs(height - REST) > 0.2) busy = true;
    });
    return busy;
  }
}
