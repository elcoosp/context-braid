/**
 * M24 T2 — the scripted clock (the TypeScript counterpart of the Rust
 * deterministic-test infrastructure's scripted clock, M24 T1).
 *
 * Tests stub `globalThis.setTimeout` with [`ScriptedClock`]'s timers and
 * drive time by hand: no real waits, fully deterministic ordering, and
 * cascade-safe advancement (a timer scheduled while advancing runs in
 * schedule order). Returns ids compatible with `clearTimeout`.
 */

interface Timer {
  id: number;
  atMs: number;
  seq: number;
  callback: () => void;
}

export class ScriptedClock {
  private nowMs: number;
  private timers = new Map<number, Timer>();
  private nextId = 1;
  private seq = 0;

  constructor(startMs = 0) {
    this.nowMs = startMs;
  }

  /** The current scripted time in milliseconds. */
  now(): number {
    return this.nowMs;
  }

  /** A `setTimeout` replacement. */
  setTimeout(callback: () => void, delayMs: number): number {
    const id = this.nextId++;
    const delay = delayMs > 0 ? delayMs : 0;
    this.timers.set(id, {
      id,
      atMs: this.nowMs + delay,
      seq: this.seq++,
      callback,
    });
    return id;
  }

  /** A `clearTimeout` replacement. */
  clearTimeout(id: number | undefined): void {
    if (id !== undefined) {
      this.timers.delete(id);
    }
  }

  /** The ids of timers scheduled but not yet fired. */
  pending(): number[] {
    return [...this.timers.keys()];
  }

  /** Advances time, firing every timer due in the window, in schedule
   * order; timers scheduled while advancing cascade correctly. */
  advance(ms: number): void {
    const deadline = this.nowMs + ms;
    for (;;) {
      const due = [...this.timers.values()]
        .filter((timer) => timer.atMs <= deadline)
        .sort((a, b) => a.atMs - b.atMs || a.seq - b.seq)
        .at(0);
      if (!due) {
        break;
      }
      this.timers.delete(due.id);
      this.nowMs = Math.max(this.nowMs, due.atMs);
      due.callback();
    }
    this.nowMs = deadline;
  }

  /** Installs the clock as the global `setTimeout`/`clearTimeout` and
   * returns the restore function. */
  install(): () => void {
    const originalSet = globalThis.setTimeout;
    const originalClear = globalThis.clearTimeout;
    const globals = globalThis as unknown as {
      setTimeout: (callback: () => void, delayMs: number) => number;
      clearTimeout: (id?: number) => void;
    };
    globals.setTimeout = (callback, delayMs) => this.setTimeout(callback, delayMs);
    globals.clearTimeout = (id) => this.clearTimeout(id);
    return () => {
      globalThis.setTimeout = originalSet;
      globalThis.clearTimeout = originalClear;
    };
  }
}
