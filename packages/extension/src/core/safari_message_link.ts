/**
 * M48 T1 (`docs/milestones/M48.md`) — the Safari native-messaging link.
 *
 * Plan line pinned here (quote for plan-fidelity):
 * - **M48 T1** — "…implement native messaging to the app/daemon through
 *   App Group + XPC/UDS bridge."
 *
 * Safari's WebKit extension host ships no `runtime.connectNative` port
 * (`nativePort: false`), only `runtime.sendNativeMessage`; the message
 * lands in the committed app container's `SafariWebExtensionHandler`
 * (`safari-app/`), which wraps it into a protocol-v2 envelope, rides the
 * App Group rendezvous (`daemon.endpoint`) to the daemon's UDS socket and
 * returns the unwrapped v1 reply.
 *
 * This module keeps the M50/M51 worker contract on that one-shot
 * transport: bounded queue while the backoff timer is pending
 * (drop-oldest, INV-13), full-jitter exponential backoff, honest
 * connected/reconnecting states (INV-15) and the M51 idempotency rule —
 * `sync_tabs` is the only type redelivered after a failure (REQ-023); a
 * non-idempotent failure is dropped with the `onDropped` hook so the
 * worker logs it and the pending `AckLink` entry resolves as a timeout,
 * never as a fabricated success (H-062).
 *
 * Deterministic per M24: the browser API, timers and jitter are all
 * injectable fakes — no sleeps, no real messaging.
 */

/** The one-shot native-messaging surface (`runtime.sendNativeMessage`). */
export type NativeMessageSender = (
  message: Record<string, unknown>,
) => Promise<unknown>;

export interface SafariMessageLinkOptions<M> {
  /** Sends one message through the container handler (the Safari API). */
  sendNativeMessage: NativeMessageSender;
  /** Routes one container reply into the worker's response handler. */
  onReply: (reply: unknown) => void;
  /** Backoff base (first reconnect delay ceiling, ms). */
  baseDelayMs: number;
  /** Backoff hard cap (ms) — the ceiling never grows past this. */
  maxDelayMs: number;
  /** Outgoing queue cap (INV-13): drop-oldest beyond it. */
  queueCap: number;
  /** Full-jitter source, injectable for deterministic tests. */
  rng?: () => number;
  /** Timer scheduler, injectable so fake timers drive the backoff. */
  schedule?: (fn: () => void, delayMs: number) => () => void;
  /**
   * M51 T2: connection-state transitions (the surface the popup reads).
   * `connected` from the first healthy dispatch, `reconnecting` while a
   * failure's backoff timer is pending.
   */
  onStateChange?: (state: 'connected' | 'reconnecting') => void;
  /**
   * Fires when a non-idempotent message is dropped after a send failure
   * (INV-15: the drop is observable, never silent). The pending `AckLink`
   * entry still resolves through its own timeout.
   */
  onDropped?: (message: M, reason: unknown) => void;
}

/**
 * The M51 idempotent type (`crates/braid-host/src/host_link/envelope.rs`
 * `IDEMPOTENT_TYPE`): the snapshot upload is the only message redelivered
 * across a failure — REQ-023 makes a re-upload a no-op on the daemon.
 */
const IDEMPOTENT_TYPE = 'sync_tabs';

/**
 * The sendNativeMessage link (M48 T1): dispatches immediately while
 * healthy, queues into a bounded drop-oldest buffer during a backoff
 * window and retries the idempotent set after full-jitter backoff
 * (`delay = rng() * min(cap, base * 2^(attempt-1))` — the M50 contract).
 */
export class SafariMessageLink<M extends Record<string, unknown>> {
  private readonly opts: SafariMessageLinkOptions<M>;
  private readonly schedule: (fn: () => void, delayMs: number) => () => void;
  private state: 'connected' | 'reconnecting' = 'reconnecting';
  private queue: M[] = [];
  private drops = 0;
  private attempt = 0;
  private pendingRetry: (() => void) | null = null;

  constructor(options: SafariMessageLinkOptions<M>) {
    this.opts = options;
    this.schedule = options.schedule ?? defaultSchedule;
  }

  /** Whether the link's last dispatch outcome is healthy. */
  get isConnected(): boolean {
    return this.state === 'connected';
  }

  /** Messages waiting in the bounded queue (backoff window only). */
  get queueLength(): number {
    return this.queue.length;
  }

  /** Messages evicted from the full queue (drop-oldest policy, INV-13). */
  get droppedCount(): number {
    return this.drops;
  }

  /**
   * Sends one message: dispatches through the container handler when
   * healthy, else queues (drop-oldest) until the backoff window drains.
   */
  send(message: M): void {
    if (this.pendingRetry === null) {
      this.dispatch(message);
      return;
    }
    while (this.queue.length >= this.opts.queueCap) {
      this.queue.shift();
      this.drops += 1;
    }
    this.queue.push(message);
  }

  /** Test seam: cancels a pending backoff timer. */
  dispose(): void {
    if (this.pendingRetry) {
      this.pendingRetry();
      this.pendingRetry = null;
    }
  }

  private dispatch(message: M): void {
    this.report('connected');
    this.opts
      .sendNativeMessage(message)
      .then((reply) => {
        this.attempt = 0;
        this.opts.onReply(reply);
        this.drain();
      })
      .catch((reason: unknown) => {
        this.handleFailure(message, reason);
      });
  }

  /**
   * One send failure: honest `reconnecting` state, then the idempotent
   * set requeues for exactly one redelivery after the backoff delay while
   * a non-idempotent message is dropped observably (`onDropped`). The
   * drain timer is scheduled only when there is something to drain — with
   * an empty queue the next send is itself the reconnect probe.
   */
  private handleFailure(message: M, reason: unknown): void {
    this.report('reconnecting');
    this.attempt += 1;
    const retrying = isIdempotent(message);
    if (!retrying) {
      this.opts.onDropped?.(message, reason);
    } else {
      this.queue.unshift(message);
    }
    if (this.pendingRetry !== null || this.queue.length === 0) {
      return;
    }
    const delay = this.nextDelayMs();
    const cancel = this.schedule(() => {
      this.pendingRetry = null;
      this.drain();
    }, delay);
    this.pendingRetry = cancel;
  }

  /** Dispatches queued messages in order (oldest first). */
  private drain(): void {
    while (this.queue.length > 0 && this.pendingRetry === null) {
      const message = this.queue.shift();
      if (message !== undefined) {
        this.dispatch(message);
      }
    }
  }

  /** `rng() * min(maxDelayMs, baseDelayMs * 2^(attempt-1))` — full jitter. */
  private nextDelayMs(): number {
    const ceiling = Math.min(
      this.opts.maxDelayMs,
      this.opts.baseDelayMs * 2 ** Math.max(this.attempt - 1, 0),
    );
    const rng = this.opts.rng ?? Math.random;
    return Math.floor(rng() * ceiling);
  }

  /** M51 T2: one transition per state change (no repeated reports). */
  private report(state: 'connected' | 'reconnecting'): void {
    if (this.state === state) return;
    this.state = state;
    this.opts.onStateChange?.(state);
  }
}

/** Whether the message is the idempotent snapshot upload (REQ-023). */
function isIdempotent(message: Record<string, unknown>): boolean {
  return message.type === IDEMPOTENT_TYPE;
}

/** Default scheduler over the global timers (fake-timer friendly). */
function defaultSchedule(fn: () => void, delayMs: number): () => void {
  const handle = setTimeout(fn, delayMs);
  return () => clearTimeout(handle);
}
