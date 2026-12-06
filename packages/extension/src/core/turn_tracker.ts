/**
 * M40 — streaming-aware turn tracking (`docs/milestones/M40.md`): turn
 * boundaries derived from adapter-declared anchors (T1: stop button,
 * composer locked, last assistant message container) with the network
 * generation requests as the corroborating signal (T2), emitting
 * `turn.started/turn.completed` events with duration for later analytics
 * (T3, M185).
 *
 * Rules the tests pin:
 * - A turn opens when a matching generation request starts (network is the
 *   earliest boundary signal) or streaming/composer anchors appear.
 * - A turn closes when the anchors settle (`streaming`/`composerLocked`
 *   gone) **and** the assistant message count grew since the turn opened
 *   (a response turn), or when the request bookkeeping drains while the
 *   anchors are settled (an artifact-only turn — network-quiet).
 * - Request-id bookkeeping is persisted through the [`TurnPersistence`]
 *   seam, so an MV3 service-worker restart mid-stream keeps the open turn
 *   and the in-flight ids (T2) — the completion after the restart spans
 *   the restart in its duration.
 *
 * The tracker is pure bookkeeping: no DOM access (anchors arrive as
 * snapshots from the engine), no clock (timestamps ride the events).
 */

/** The anchor snapshot an engine tick contributes (T1). */
export interface TurnAnchorSnapshot {
  /** Any adapter-declared streaming anchor (stop button, thinking marker). */
  streaming: boolean;
  /** Any adapter-declared composer-locked anchor. */
  composerLocked: boolean;
  /** Count of adapter-declared assistant message containers. */
  assistantCount: number;
}

/** A turn lifecycle event (T3). */
export interface TurnEvent {
  type: 'turn.started' | 'turn.completed';
  /** Stable turn id: `<conversationId>#<epoch>`. */
  turnId: string;
  /** Epoch-ms of the boundary. */
  atMs: number;
  /** `completed` only: `atMs − startedAtMs`, spanning SW restarts (T2). */
  durationMs?: number;
  /** The conversation the turn belongs to, when known. */
  conversationId?: string;
  /** How the boundary was detected (explainability). */
  reason: 'network' | 'anchors' | 'network-quiet';
}

/** One network request the tracker books (T2). */
export interface TurnNetworkEvent {
  atMs: number;
  phase: 'start' | 'end';
  requestId: string;
  url: string;
  method: string;
}

/** The state that crosses a service-worker restart (T2). */
export interface TurnPersistenceState {
  openTurn: {
    turnId: string;
    startedAtMs: number;
    assistantCountAtStart: number;
    streaming: boolean;
  } | null;
  /** In-flight generation request ids (capped; stale ids sweep at tick). */
  inFlightRequests: string[];
  /** Monotonic per-tab turn epoch for stable turn ids. */
  turnEpoch: number;
}

/** The persistence seam (T2); the worker backs it with storage.session. */
export interface TurnPersistence {
  save(state: TurnPersistenceState): Promise<void> | void;
  load(): Promise<TurnPersistenceState | null> | TurnPersistenceState | null;
}

/** A generation-request pattern predicate (per-platform, T2). */
export type TurnNetworkFilter = (url: string, method: string) => boolean;

export interface TurnTrackerOptions {
  /** Conversation id the turn ids anchor to (M39 identity). */
  conversationId?: string;
  /** Persistence seam; without one the tracker is memory-only (tests). */
  persistence?: TurnPersistence;
  /** Which requests count as generation traffic (default: all starts). */
  networkFilter?: TurnNetworkFilter;
  /** Cap on the persisted in-flight id list (INV-13 style bound). */
  maxInFlight?: number;
}

const DEFAULT_MAX_IN_FLIGHT = 64;
/** A generation request older than this is swept: real ones never run
 * this long, so a stale id (its end event lost in a restart) cannot pin a
 * turn open forever. */
const REQUEST_STALE_MS = 60_000;

/** The per-tab turn tracker (M40). */
export class TurnTracker {
  private conversationId?: string;
  private persistence?: TurnPersistence;
  private networkFilter?: TurnNetworkFilter;
  private maxInFlight: number;
  private openTurn: {
    turnId: string;
    startedAtMs: number;
    assistantCountAtStart: number;
    streaming: boolean;
  } | null = null;
  private inFlight = new Map<string, number>();
  private turnEpoch = 0;

  constructor(options: TurnTrackerOptions = {}) {
    this.conversationId = options.conversationId;
    this.persistence = options.persistence;
    this.networkFilter = options.networkFilter;
    this.maxInFlight = options.maxInFlight ?? DEFAULT_MAX_IN_FLIGHT;
  }

  /** Restores persisted bookkeeping (T2); call once after construction. */
  async restore(): Promise<void> {
    if (!this.persistence) return;
    try {
      const state = await this.persistence.load();
      if (!state) return;
      this.openTurn = state.openTurn;
      this.turnEpoch = state.turnEpoch;
      this.inFlight = new Map(state.inFlightRequests.map((id) => [id, 0]));
    } catch {
      // Corrupt persistence must not break turn tracking: start fresh.
    }
  }

  /** The tracker's persistence snapshot (also the test seam). */
  snapshot(): TurnPersistenceState {
    return {
      openTurn: this.openTurn,
      inFlightRequests: [...this.inFlight.keys()],
      turnEpoch: this.turnEpoch,
    };
  }

  /** Feeds one engine tick's anchor snapshot (T1); returns the events. */
  observeTick(atMs: number, snapshot: TurnAnchorSnapshot): TurnEvent[] {
    const events: TurnEvent[] = [];
    if (this.openTurn) {
      this.openTurn.streaming = snapshot.streaming || snapshot.composerLocked;
      const settled = !snapshot.streaming && !snapshot.composerLocked;
      const grew = snapshot.assistantCount > this.openTurn.assistantCountAtStart;
      if (settled && grew) {
        events.push(this.complete(atMs, 'anchors'));
      }
    } else if (snapshot.streaming || snapshot.composerLocked) {
      events.push(this.open(atMs, 'anchors', snapshot.assistantCount));
    }
    this.persist();
    return events;
  }

  /** Feeds one network request event (T2); returns the events. */
  observeNetwork(event: TurnNetworkEvent): TurnEvent[] {
    const matches = this.networkFilter?.(event.url, event.method) ?? true;
    if (!matches) return [];
    const events: TurnEvent[] = [];
    if (event.phase === 'start') {
      this.inFlight.set(event.requestId, event.atMs);
      while (this.inFlight.size > this.maxInFlight) {
        const oldest = [...this.inFlight.entries()].sort((a, b) => a[1] - b[1]).at(0)?.[0];
        if (oldest === undefined) break;
        this.inFlight.delete(oldest);
      }
      if (!this.openTurn) {
        events.push(this.open(event.atMs, 'network', Number.NaN));
      }
    } else {
      this.inFlight.delete(event.requestId);
      // Network-quiet completion: the bookkeeping drained while the anchors
      // (if any were declared) are settled — the artifact-only turn path.
      if (this.openTurn && !this.openTurn.streaming && this.inFlight.size === 0) {
        events.push(this.complete(event.atMs, 'network-quiet'));
      }
    }
    this.persist();
    return events;
  }

  /** Sweeps stale request ids at a periodic tick (worker flush path). */
  sweep(atMs: number): void {
    for (const [id, at] of this.inFlight) {
      if (atMs - at >= REQUEST_STALE_MS) this.inFlight.delete(id);
    }
  }

  private open(
    atMs: number,
    reason: TurnEvent['reason'],
    assistantCountAtStart: number,
  ): TurnEvent {
    this.turnEpoch += 1;
    const turnId = `${this.conversationId ?? 'tab'}#${this.turnEpoch}`;
    this.openTurn = {
      turnId,
      startedAtMs: atMs,
      assistantCountAtStart: Number.isNaN(assistantCountAtStart) ? 0 : assistantCountAtStart,
      streaming: reason === 'anchors',
    };
    return { type: 'turn.started', turnId, atMs, conversationId: this.conversationId, reason };
  }

  private complete(atMs: number, reason: TurnEvent['reason']): TurnEvent {
    const open = this.openTurn;
    this.openTurn = null;
    return {
      type: 'turn.completed',
      turnId: open!.turnId,
      atMs,
      durationMs: atMs - open!.startedAtMs,
      conversationId: this.conversationId,
      reason,
    };
  }

  private persist(): void {
    if (!this.persistence) return;
    void Promise.resolve(this.persistence.save(this.snapshot())).catch(() => {});
  }
}
