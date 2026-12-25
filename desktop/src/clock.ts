// Time as a dependency, so tests don't have to wait for it.
export interface Clock {
  /** Milliseconds that only move forward. */
  now(): number;
  /** Runs once, after a while. Returns how to call it off. */
  after(ms: number, run: () => void): () => void;
}

export const systemClock: Clock = {
  now: () => performance.now(),
  after(ms, run) {
    const timer = setTimeout(run, ms);
    return () => clearTimeout(timer);
  },
};

export function pause(clock: Clock, ms: number): Promise<void> {
  return new Promise((resolve) => {
    clock.after(ms, resolve);
  });
}

/** Settles like `work`, or rejects with `code` when it takes too long. */
export function within<T>(
  clock: Clock,
  ms: number,
  work: Promise<T>,
  code: string,
): Promise<T> {
  return new Promise((resolve, reject) => {
    const cancel = clock.after(ms, () => reject(code));
    work.then(
      (value) => {
        cancel();
        resolve(value);
      },
      (error: unknown) => {
        cancel();
        reject(error);
      },
    );
  });
}
