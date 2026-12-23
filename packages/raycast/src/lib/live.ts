import {
  BraidClient,
  DashboardFeed,
  errorCodeByCode,
} from "@context-braid/client";
import type { Envelope, ProjectWorkspace } from "@context-braid/client";
import { OptimisticOverlay } from "./optimistic";

/**
 * The live dashboard controller (M102 T1, `docs/milestones/M102.md`):
 * "Use `dashboard.subscribe` through the shared client with reconnect; apply
 * deltas to local state with memoized derived data."
 *
 * One controller owns one `BraidClient` + one `DashboardFeed` (M8) with an
 * added reconnect policy: capped exponential backoff, deterministic via the
 * injectable {@linkcode LiveOptions.scheduleTimer} (M24: fakes, not sleeps).
 *
 * A1: while idle the controller sends no periodic daemon work — updates
 * arrive as pushes and the composite snapshot is reference-stable (INV-04).
 * The connection status is honest (INV-15): `live`, `stale` (feed resync),
 * `down` (socket loss) and `connecting` are distinct states. The optimistic
 * mute overlay (M102 T2) rides the same snapshot and reconciles on the
 * daemon's own events.
 */

export type ConnectionStatus = "connecting" | "live" | "stale" | "down";

/** One CodedError-shaped transport failure for the empty states. */
export interface LiveError {
  code: number;
  codeId: string;
  title: string;
  remedy: string;
}

export interface LiveDashboardSnapshot {
  status: ConnectionStatus;
  /** Reference-stable project list (INV-04) with the optimistic overlay applied. */
  projects: ProjectWorkspace[];
  wasLive: boolean;
  error: LiveError | null;
}

export interface LiveOptions {
  socketPath?: string;
  clientVersion?: string;
  /** Reconnect backoff base in ms (default 1000). */
  reconnectBaseMs?: number;
  /** Reconnect backoff cap in ms (default 15000). */
  reconnectCapMs?: number;
  /** Injectable timer for deterministic backoff (default setTimeout). */
  scheduleTimer?: (fn: () => void, ms: number) => () => void;
}

type Listener = () => void;

const E1005 = errorCodeByCode(1005);

/** Capped exponential reconnect delay: base, base×2, … capped. */
function backoffDelay(attempt: number, baseMs: number, capMs: number): number {
  return Math.min(capMs, baseMs * 2 ** Math.max(0, attempt - 1));
}

export class LiveDashboard {
  private readonly options: Required<
    Pick<LiveOptions, "reconnectBaseMs" | "reconnectCapMs">
  > &
    LiveOptions;
  private client: BraidClient | null = null;
  private feed: DashboardFeed | null = null;
  private readonly optimistic = new OptimisticOverlay();
  private status: ConnectionStatus = "connecting";
  private wasLive = false;
  private error: LiveError | null = null;
  private readonly listeners = new Set<Listener>();
  private cached: LiveDashboardSnapshot | null = null;
  private stopped = false;
  private reconnectAttempt = 0;
  private cancelTimer: (() => void) | null = null;
  private starting = false;

  constructor(options: LiveOptions = {}) {
    this.options = {
      reconnectBaseMs: options.reconnectBaseMs ?? 1000,
      reconnectCapMs: options.reconnectCapMs ?? 15000,
      ...options,
    };
  }

  /** Connects, handshakes and subscribes (idempotent; safe to re-call). */
  async start(): Promise<void> {
    if (this.stopped || this.starting) return;
    this.starting = true;
    this.status = "connecting";
    this.invalidate();
    try {
      const client = new BraidClient({
        socketPath: this.options.socketPath,
        timeoutMs: 5000,
      });
      client.onClose(() => this.onDisconnect());
      await client.openSession("raycast", this.options.clientVersion);
      const feed = new DashboardFeed(client);
      await feed.start(true);
      this.client = client;
      this.feed = feed;
      feed.subscribe(() => this.onFeedChange());
      this.status = feed.getSnapshot().recovering ? "stale" : "live";
      this.wasLive = true;
      this.error = null;
      this.reconnectAttempt = 0;
      this.invalidate();
    } catch (err) {
      this.error = transportError(err);
      this.status = "down";
      this.invalidate();
      this.scheduleReconnect();
    } finally {
      this.starting = false;
    }
  }

  /** Stops the controller and cancels any pending reconnect. */
  async stop(): Promise<void> {
    this.stopped = true;
    this.cancelTimer?.();
    this.cancelTimer = null;
    await this.teardown();
    this.status = "down";
    this.invalidate();
  }

  /** Forces an immediate reconnect attempt (the "Retry now" action). */
  async retryNow(): Promise<void> {
    this.cancelTimer?.();
    this.cancelTimer = null;
    this.reconnectAttempt = 0;
    await this.teardown();
    await this.start();
  }

  readonly subscribe = (listener: Listener): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  readonly getSnapshot = (): LiveDashboardSnapshot => {
    if (this.cached) return this.cached;
    const feedState = this.feed?.getSnapshot();
    const projects = this.optimistic.applyTo(
      feedState ? feedState.projects : [],
    );
    this.cached = {
      status: this.status,
      projects,
      wasLive: this.wasLive,
      error: this.error,
    };
    return this.cached;
  };

  /**
   * Runs a v2 catalogue request over the live connection (M102 T2's action
   * path: `repo.mute`, `tab.focus`, `repo.open`, `config.set` — the methods
   * the scope matrix grants the raycast role).
   */
  async requestAction(
    method: string,
    params?: Record<string, unknown>,
  ): Promise<Envelope> {
    const client = this.client;
    if (!client) {
      // Down/offline: fail immediately so the caller rolls back + toasts.
      throw new Error("daemon connection is not live");
    }
    return client.request(method, params);
  }

  /** Applies an optimistic mute for one repository (M102 T2). */
  optimisticMute(repoName: string, mutedUntilMs: number, nowMs: number): void {
    this.optimistic.applyMute(repoName, mutedUntilMs, nowMs);
    this.invalidate();
  }

  /** Applies an optimistic unmute for one repository (M102 T2). */
  optimisticUnmute(repoName: string, nowMs: number): void {
    this.optimistic.applyUnmute(repoName, nowMs);
    this.invalidate();
  }

  /** Rolls one optimistic expectation back (action failure path). */
  rollbackOptimistic(repoName: string): boolean {
    const changed = this.optimistic.rollback(repoName);
    if (changed) this.invalidate();
    return changed;
  }

  private onFeedChange(): void {
    const feedState = this.feed?.getSnapshot();
    if (!feedState) return;
    // M102 T2: the daemon's own event reconciles pending expectations.
    if (this.optimistic.reconcile(feedState.projects)) {
      this.cached = null;
    }
    this.status = feedState.recovering ? "stale" : "live";
    this.invalidate();
  }

  private onDisconnect(): void {
    if (this.stopped) return;
    this.status = "down";
    this.error = E1005
      ? {
          code: E1005.code,
          codeId: E1005.id,
          title: E1005.title,
          remedy: E1005.remedy,
        }
      : {
          code: 1005,
          codeId: "E1005",
          title: "Daemon socket unavailable",
          remedy: "Start the daemon with `braid daemon`.",
        };
    this.invalidate();
    this.scheduleReconnect();
  }

  private scheduleReconnect(): void {
    if (this.stopped || this.cancelTimer) return;
    this.reconnectAttempt += 1;
    const delay = backoffDelay(
      this.reconnectAttempt,
      this.options.reconnectBaseMs,
      this.options.reconnectCapMs,
    );
    const schedule =
      this.options.scheduleTimer ??
      ((fn: () => void, ms: number) => {
        const t = setTimeout(fn, ms);
        return () => clearTimeout(t);
      });
    this.cancelTimer = schedule(() => {
      this.cancelTimer = null;
      void this.reconnect();
    }, delay);
  }

  private async reconnect(): Promise<void> {
    if (this.stopped) return;
    await this.teardown();
    await this.start();
    // Still down? The next attempt is already scheduled by start()'s catch.
  }

  private async teardown(): Promise<void> {
    const feed = this.feed;
    this.feed = null;
    const client = this.client;
    this.client = null;
    if (feed) await feed.stop().catch(() => undefined);
    if (client) await client.close().catch(() => undefined);
  }

  private invalidate(): void {
    this.cached = null;
    for (const listener of this.listeners) listener();
  }
}

/** Maps any connection failure onto the M29 catalogue (transport → E1005). */
function transportError(err: unknown): LiveError {
  const fallback = E1005 ?? {
    id: "E1005",
    code: 1005,
    title: "Daemon socket unavailable",
    remedy:
      "Start the daemon with `braid daemon`, then retry; `braid doctor` diagnoses socket paths.",
  };
  const detail =
    err instanceof Error && err.message.length > 0
      ? err.message
      : "connection failed";
  return {
    code: fallback.code,
    codeId: fallback.id,
    title: fallback.title,
    remedy: `${fallback.remedy} (${detail})`,
  };
}
