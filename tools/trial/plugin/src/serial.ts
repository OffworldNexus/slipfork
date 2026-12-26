/**
 * Per-session serial queue for the trial's shell calls (trial #361, phase C).
 *
 * A call waits for the previous shell call of the same session to finish, so a `git commit` and the
 * `git push` the model sends beside it never race. The call finishes in `execute.after`. A call that
 * never reports back (no after hook) delays the next one by at most `waitMs`, never forever.
 */
export class SerialGate {
  private readonly tails = new Map<string, Promise<void>>();
  private readonly finishers = new Map<string, () => void>();

  constructor(private readonly waitMs: number = 60_000) {}

  /** Resolves when the previous call under `key` has finished, or after `waitMs`, whichever is first. */
  enter(key: string, call: string): Promise<void> {
    const previous = this.tails.get(key) ?? Promise.resolve();
    let finish: () => void = () => {};
    const done = new Promise<void>((resolve) => {
      finish = resolve;
    });
    this.finishers.set(call, finish);
    this.tails.set(key, done);
    return new Promise<void>((resolve) => {
      const timer = setTimeout(resolve, this.waitMs);
      void previous.then(() => {
        clearTimeout(timer);
        resolve();
      });
    });
  }

  /** Marks `call` finished, which lets the next call under its key proceed. */
  leave(call: string): void {
    const finish = this.finishers.get(call);
    this.finishers.delete(call);
    finish?.();
  }
}
