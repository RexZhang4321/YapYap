// How long each step took after the user stopped talking. Kept in memory only.
export type Step = "closing" | "live" | "recording" | "tidying" | "pasting";

export interface StepTime {
  step: Step;
  ms: number;
}

export class Timings {
  readonly steps: StepTime[] = [];
  /** From letting go to the paste. Null when nothing was pasted. */
  total: number | null = null;
  private readonly from: number;
  private last: number;
  private skipped = 0;
  constructor(private readonly now: () => number) {
    this.from = this.last = now();
  }
  /** Ends a step that began when the previous one ended. */
  mark(step: Step) {
    const now = this.now();
    this.steps.push({ step, ms: Math.max(0, now - this.last) });
    this.last = now;
  }
  /** Leaves out time spent waiting for something that is nobody's step. */
  skip() {
    const now = this.now();
    this.skipped += now - this.last;
    this.last = now;
  }
  finish() {
    this.total = Math.max(0, this.now() - this.from - this.skipped);
  }
  get(step: Step): number | null {
    return this.steps.find((time) => time.step === step)?.ms ?? null;
  }
}
