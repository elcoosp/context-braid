import type { Envelope } from "@context-braid/client";
import type { SessionSummary } from "../view-model/turnTimeline";

/**
 * The M104 session-summaries seam (`docs/milestones/M104.md` T1: "detail
 * shows turn timeline, artifact list and context actions"). The cockpit
 * rides the M102 live subscription, so the M72 `session.list` summaries are
 * fetched over the *same live connection* through the controller's
 * `requestAction`, triggered by the dashboard's own events — no timer runs
 * while the dashboard is quiet (M102 A1: no periodic daemon work).
 *
 * Determinism (M24: fakes, not sleeps): the debounce and the minimum
 * refetch interval both ride the injectable `scheduleTimer`, mirroring
 * `LiveOptions.scheduleTimer`. The snapshot is reference-stable (INV-04)
 * and honest (INV-15): `unavailable` is a distinct state, never rendered as
 * "no sessions".
 */

export type SessionsStatus =
  "idle" | "loading" | "ready" | "unavailable" | "stale";

export interface SessionsSnapshot {
  status: SessionsStatus;
  /** The M72 summaries, empty until the first successful fetch. */
  sessions: SessionSummary[];
}

export interface RepoSessionsOptions {
  /** The live connection's action runner (`LiveDashboard.requestAction`). */
  request: (
    method: string,
    params?: Record<string, unknown>,
  ) => Promise<Envelope>;
  /** Debounce for a burst of feed updates (default 500 ms). */
  debounceMs?: number;
  /** Minimum wall time between two daemon fetches (default 30 s). */
  minIntervalMs?: number;
  /** Injectable timer (default setTimeout) — M24 determinism seam. */
  scheduleTimer?: (fn: () => void, ms: number) => () => void;
}

type Listener = () => void;

/** Builds the repo-set signature the fetch is keyed on. */
function repoSignature(projects: Array<{ repo_name: string }>): string {
  return projects
    .map((p) => p.repo_name)
    .sort()
    .join("\n");
}

export class RepoSessionsController {
  private readonly request: RepoSessionsOptions["request"];
  private readonly debounceMs: number;
  private readonly minIntervalMs: number;
  private readonly schedule: (fn: () => void, ms: number) => () => void;
  private readonly listeners = new Set<Listener>();
  private snapshot: SessionsSnapshot = { status: "idle", sessions: [] };
  private lastSignature: string | null = null;
  private lastFetchAtMs = 0;
  private cancelTimer: (() => void) | null = null;
  private timerGeneration = 0;
  private stopped = false;
  private inFlight = false;

  constructor(options: RepoSessionsOptions) {
    this.request = options.request;
    this.debounceMs = options.debounceMs ?? 500;
    this.minIntervalMs = options.minIntervalMs ?? 30_000;
    this.schedule =
      options.scheduleTimer ??
      ((fn: () => void, ms: number) => {
        const t = setTimeout(fn, ms);
        return () => clearTimeout(t);
      });
  }

  /** Subscribes to snapshot changes; returns the unsubscribe function. */
  readonly subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): SessionsSnapshot => this.snapshot;

  /**
   * Called on every dashboard feed change. Fetches once per repo-set change
   * (debounced); inside the min interval the change stays pending (`stale`)
   * until a catch-up fetch after the interval.
   */
  sync(projects: Array<{ repo_name: string }>): void {
    if (this.stopped) return;
    const signature = repoSignature(projects);
    if (signature === this.lastSignature) return;
    this.lastSignature = signature;
    this.scheduleFetch(this.debounceMs);
  }

  /** Cancels any pending fetch; the controller reports `idle` again. */
  stop(): void {
    this.stopped = true;
    this.cancelTimer?.();
    this.cancelTimer = null;
    this.timerGeneration += 1;
    this.lastSignature = null;
    this.setSnapshot({ status: "idle", sessions: [] });
  }

  private scheduleFetch(delayMs: number): void {
    this.cancelTimer?.();
    this.timerGeneration += 1;
    const generation = this.timerGeneration;
    const earliest = this.lastFetchAtMs + this.minIntervalMs;
    const waitMs = Math.max(delayMs, earliest - Date.now());
    this.setSnapshot((prev) =>
      prev.status === "ready"
        ? { status: "stale", sessions: prev.sessions }
        : prev,
    );
    this.cancelTimer = this.schedule(() => {
      if (this.stopped || generation !== this.timerGeneration) return;
      this.cancelTimer = null;
      void this.fetch();
    }, waitMs);
  }

  private async fetch(): Promise<void> {
    if (this.inFlight) return;
    this.inFlight = true;
    // Loading keeps the last-good sessions so the timeline rides the same
    // reference until the fetch resolves (INV-04).
    this.setSnapshot((prev) => ({
      status: "loading",
      sessions: prev.sessions,
    }));
    this.lastFetchAtMs = Date.now();
    try {
      const envelope = await this.request("session.list");
      const result = (envelope.result ?? {}) as { sessions?: SessionSummary[] };
      const sessions = Array.isArray(result.sessions) ? result.sessions : [];
      this.setSnapshot({ status: "ready", sessions });
    } catch {
      // Honest degradation (INV-15): unavailable is a distinct state — the
      // sessions list clears (the cockpit renders the unavailable marker,
      // never a guessed "no sessions").
      this.setSnapshot({ status: "unavailable", sessions: [] });
    } finally {
      this.inFlight = false;
    }
  }

  private setSnapshot(
    next: SessionsSnapshot | ((prev: SessionsSnapshot) => SessionsSnapshot),
  ): void {
    const resolved = typeof next === "function" ? next(this.snapshot) : next;
    if (resolved === this.snapshot) return;
    // INV-04: rebuild only when the content actually changed.
    if (
      resolved.status === this.snapshot.status &&
      resolved.sessions === this.snapshot.sessions
    ) {
      return;
    }
    this.snapshot = resolved;
    for (const listener of this.listeners) listener();
  }
}
