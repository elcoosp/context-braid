/**
 * M50 — Extension service-worker resilience primitives
 * (`docs/milestones/M50.md`): the reconnecting native-port link (T3), the
 * bounded per-tab maps (T4/INV-13) and the write-behind batching for
 * `storage.session` (T1).
 *
 * MV3 kills the service worker at any moment: the primitives are pure and
 * injectable (clock, rng, scheduler) so the chaos tests (A1) run them under
 * fake timers — no sleeps, no real network (M24 deterministic-test rule).
 */

/**
 * The port surface the link needs — `browser.runtime.connectNative` ports
 * (and the testkit fake) satisfy it structurally.
 */
export interface LinkPort<M> {
  postMessage(message: M): void;
  onDisconnect: { addListener(listener: () => void): void };
}

export interface PortLinkOptions<M> {
  /** Opens one native-port connection (the worker's `connectNative`). */
  connect: () => LinkPort<M>;
  /** Delivers one message to a connected port (throws ⇒ disconnect). */
  onSend: (message: M, port: LinkPort<M>) => void;
  /** Backoff base (first reconnect delay ceiling, ms). */
  baseDelayMs: number;
  /** Backoff hard cap (ms) — the ceiling never grows past this. */
  maxDelayMs: number;
  /** Outgoing queue cap (INV-13): drop-oldest beyond it. */
  queueCap: number;
  /** Full-jitter source, injectable for deterministic tests. */
  rng?: () => number;
  /** Timer scheduler, injectable so fake timers drive the reconnects. */
  schedule?: (fn: () => void, delayMs: number) => () => void;
  /**
   * M51 T2: connection-state transitions (the surface the popup reads).
   * `connected` on a live port, `reconnecting` while it is down.
   */
  onStateChange?: (state: 'connected' | 'reconnecting') => void;
}

/**
 * The native-port link (M50 T3): sends through the live port, queues into a
 * bounded drop-oldest buffer while disconnected, and reconnects with
 * exponential backoff under full jitter (`delay = rng() * min(cap, base *
 * 2^(attempt-1))`). On reconnect the queue drains in order, so the daemon
 * receives the freshest snapshot exactly once (INV-14: the snapshot itself
 * is the idempotent carrier, REQ-023).
 */
export class PortLink<M> {
  private readonly opts: Required<Omit<PortLinkOptions<M>, 'rng' | 'schedule' | 'onStateChange'>> &
    Pick<PortLinkOptions<M>, 'rng' | 'schedule' | 'onStateChange'>;
  private readonly onStateChange: ((state: 'connected' | 'reconnecting') => void) | null;
  private port: LinkPort<M> | null = null;
  private queue: M[] = [];
  private drops = 0;
  private attempt = 0;
  private pendingReconnect: (() => void) | null = null;

  constructor(options: PortLinkOptions<M>) {
    this.opts = {
      baseDelayMs: options.baseDelayMs,
      maxDelayMs: options.maxDelayMs,
      queueCap: options.queueCap,
      connect: options.connect,
      onSend: options.onSend,
      rng: options.rng,
      schedule: options.schedule,
      onStateChange: options.onStateChange,
    };
    this.onStateChange = options.onStateChange ?? null;
    this.attach();
  }

  /** Whether a live native port exists. */
  get isConnected(): boolean {
    return this.port !== null;
  }

  /** Messages waiting in the bounded queue. */
  get queueLength(): number {
    return this.queue.length;
  }

  /** Messages evicted from the full queue (drop-oldest policy, INV-13). */
  get droppedCount(): number {
    return this.drops;
  }

  /** Sends one message: through the port when connected, else queued. */
  send(message: M): void {
    if (this.port !== null) {
      this.deliver(message);
      return;
    }
    while (this.queue.length >= this.opts.queueCap) {
      this.queue.shift();
      this.drops += 1;
    }
    this.queue.push(message);
  }

  /** Disconnect hook (the port's `onDisconnect` fires it automatically). */
  handleDisconnect(): void {
    this.port = null;
    this.attempt += 1;
    this.report('reconnecting');
    this.scheduleReconnect();
  }

  /** M51 T2: one transition per state change (no repeated reports). */
  private report(state: 'connected' | 'reconnecting'): void {
    if (this.state === state) return;
    this.state = state;
    this.onStateChange?.(state);
  }
  private state: 'connected' | 'reconnecting' = 'reconnecting';

  /** Test seam: cancels a pending reconnect timer. */
  dispose(): void {
    if (this.pendingReconnect) {
      this.pendingReconnect();
      this.pendingReconnect = null;
    }
  }

  private attach(): void {
    try {
      const port = this.opts.connect();
      port.onDisconnect.addListener(() => this.handleDisconnect());
      this.port = port;
      this.attempt = 0;
      this.report('connected');
    } catch {
      this.port = null;
      this.attempt += 1;
      this.report('reconnecting');
      this.scheduleReconnect();
    }
  }

  private deliver(message: M): void {
    const port = this.port;
    if (port === null) return;
    try {
      this.opts.onSend(message, port);
    } catch {
      this.queue.unshift(message);
      this.handleDisconnect();
    }
  }

  private scheduleReconnect(): void {
    if (this.pendingReconnect) this.pendingReconnect();
    const delay = this.nextDelayMs();
    const schedule = this.opts.schedule ?? defaultSchedule;
    const cancel = schedule(() => {
      this.pendingReconnect = null;
      this.reconnect();
    }, delay);
    this.pendingReconnect = cancel;
  }

  /** `rng() * min(maxDelayMs, baseDelayMs * 2^(attempt-1))` — full jitter. */
  private nextDelayMs(): number {
    const ceiling = Math.min(this.opts.maxDelayMs, this.opts.baseDelayMs * 2 ** Math.max(this.attempt - 1, 0));
    const rng = this.opts.rng ?? Math.random;
    return Math.floor(rng() * ceiling);
  }

  private reconnect(): void {
    this.pendingReconnect = null;
    this.port = null;
    try {
      const port = this.opts.connect();
      port.onDisconnect.addListener(() => this.handleDisconnect());
      this.port = port;
      this.attempt = 0;
      this.report('connected');
      // Drain in order: the daemon receives the queued snapshots exactly
      // once each; a mid-drain failure re-queues the remainder.
      while (this.queue.length > 0 && this.port !== null) {
        const message = this.queue.shift()!;
        this.deliver(message);
      }
    } catch {
      this.port = null;
      this.attempt += 1;
      this.report('reconnecting');
      this.scheduleReconnect();
    }
  }
}

/** Default scheduler over the global timers (fake-timer friendly). */
function defaultSchedule(fn: () => void, delayMs: number): () => void {
  const handle = setTimeout(fn, delayMs);
  return () => clearTimeout(handle);
}

/**
 * A `Map` with a hard capacity (M50 T4, INV-13): beyond the cap the
 * oldest-inserted entries are evicted. Re-setting an existing key keeps its
 * insertion position (Map semantics), so hot entries are not evicted.
 */
export class BoundedMap<K, V> extends Map<K, V> {
  private readonly cap: number;

  constructor(cap: number, entries?: ReadonlyArray<[K, V]>) {
    super(entries);
    this.cap = Math.max(cap, 1);
    this.evict();
  }

  override set(key: K, value: V): this {
    super.set(key, value);
    this.evict();
    return this;
  }

  private evict(): void {
    while (this.size > this.cap) {
      const oldest = super.keys().next();
      if (oldest.done) break;
      super.delete(oldest.value);
    }
  }
}

export interface WriteBehindArea {
  set(data: Record<string, unknown>): Promise<void>;
}

export interface WriteBehindOptions {
  /** Batch interval (ms) — one `set()` per interval carries every key. */
  intervalMs: number;
  /** Timer scheduler, injectable so fake timers drive the flushes. */
  schedule?: (fn: () => void, delayMs: number) => () => void;
}

export interface WriteBehind {
  /** Marks one key dirty; the next interval boundary carries its value. */
  set(key: string, value: unknown): void;
  /** Test seam + shutdown path: flush immediately. */
  flushNow(): Promise<void>;
  /** Distinct dirty keys waiting for the next batch. */
  readonly pendingCount: number;
}

/**
 * Write-behind batching for `storage.session` (M50 T1): state mutations
 * mark keys dirty; one interval boundary later a single `set()` carries
 * every dirty key. The per-event get-modify-set round trips are gone —
 * the worker keeps the authoritative mirror and only the batched write
 * crosses into storage (INV-13: bounded I/O under bursts).
 */
export function createWriteBehind(
  area: WriteBehindArea,
  options: WriteBehindOptions,
): WriteBehind {
  const pending = new Map<string, unknown>();
  let timer: (() => void) | null = null;
  const schedule = options.schedule ?? defaultSchedule;

  const flush = async (): Promise<void> => {
    timer = null;
    if (pending.size === 0) return;
    const batch = Object.fromEntries(pending);
    pending.clear();
    await area.set(batch);
  };

  return {
    set(key: string, value: unknown): void {
      pending.set(key, value);
      if (timer === null) {
        timer = schedule(() => void flush(), options.intervalMs);
      }
    },
    flushNow: async (): Promise<void> => {
      if (timer !== null) {
        timer();
        timer = null;
      }
      await flush();
    },
    get pendingCount(): number {
      return pending.size;
    },
  };
}
