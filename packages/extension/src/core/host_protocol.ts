/**
 * M51 — Extension-to-host protocol v2 adoption, extension side
 * (`docs/milestones/M51.md` T2): message ids with real acks, idempotency
 * keys for `tab.sync` batches and the connection state the popup reads.
 *
 * The transport itself stays the M50 `PortLink` (bounded queue, backoff
 * reconnect); this layer tracks the in-flight acks on top of it: every sent
 * message carries a unique `id`, the daemon's reply (stamped by the host
 * with the same id) resolves the pending entry, and a silent daemon
 * resolves it as a timeout instead of a fabricated success (the host-side
 * H-062 rule, mirrored here).
 */

/** The connection states the popup surfaces (M51 T2). */
export type LinkState = 'connected' | 'reconnecting';

/** A reply the daemon stamped with a request's message id. */
export interface AckReply {
  type?: string;
  id?: string;
}

export interface AckLinkOptions {
  /** How long a reply may take before the pending entry times out. */
  ackTimeoutMs: number;
  /** Timer scheduler, injectable so fake timers drive the timeouts. */
  schedule?: (fn: () => void, delayMs: number) => () => void;
}

interface PendingAck {
  resolve: (reply: Record<string, unknown>) => void;
  reject: (reason: Error) => void;
  cancel: () => void;
}

/**
 * Ack tracking over the native-port link (M51 T2): `send` assigns the
 * message id and registers the pending ack; `handleResponse` resolves the
 * entry whose id the host echoed **with the reply payload** (the M52 popup
 * dashboard query reads the `dashboard_response` body this way). Timeouts
 * reject — the caller logs them; nothing is ever fabricated as delivered.
 */
export class AckLink<M extends Record<string, unknown>> {
  private readonly link: { send(message: M): void };
  private readonly ackTimeoutMs: number;
  private readonly schedule: (fn: () => void, delayMs: number) => () => void;
  private readonly pending = new Map<string, PendingAck>();
  private seq = 0;

  /** Fires when a pending ack times out (id included) — observability hook. */
  onTimeout: ((id: string) => void) | null = null;

  constructor(link: { send(message: M): void }, options: AckLinkOptions) {
    this.link = link;
    this.ackTimeoutMs = options.ackTimeoutMs;
    this.schedule = options.schedule ?? defaultSchedule;
  }

  /** Sends the message with a fresh id and registers the pending ack. */
  send(message: M): { id: string; reply: Promise<Record<string, unknown>> } {
    this.seq += 1;
    const id = `cb-${this.seq}-${Date.now().toString(36)}`;
    let resolve: (reply: Record<string, unknown>) => void = () => {};
    let reject: (reason: Error) => void = () => {};
    const reply = new Promise<Record<string, unknown>>((res, rej) => {
      resolve = res;
      reject = rej;
    });
    const cancel = this.schedule(() => {
      if (!this.pending.delete(id)) return;
      this.onTimeout?.(id);
      reject(new Error(`ack timeout for ${id} (${message.type ?? 'message'})`));
    }, this.ackTimeoutMs);
    this.pending.set(id, { resolve, reject, cancel });
    // A default handler marks the promise as handled: a worker that never
    // awaits the ack must not crash on the timeout rejection — the
    // `onTimeout` hook is the observability path (M51 T2).
    reply.catch(() => {});
    this.link.send({ ...message, id });
    return { id, reply };
  }

  /**
   * Routes one inbound message through the pending map. Returns `true` when
   * the message was an ack/error for a tracked id (consumed); daemon pushes
   * (`sync_config`, `config.changed`, `browser_command`) carry no tracked id
   * and fall through to the regular handlers.
   */
  handleResponse(message: AckReply): boolean {
    if (message?.type !== 'ack' && message?.type !== 'error') return false;
    const id = message.id;
    if (!id) return false;
    const entry = this.pending.get(id);
    if (!entry) return false;
    this.pending.delete(id);
    entry.cancel();
    if (message.type === 'error') {
      entry.reject(new Error(`daemon error reply for ${id}`));
    } else {
      entry.resolve(message as Record<string, unknown>);
    }
    return true;
  }

  /** Acks still waiting (bounded by the ack timeout each). */
  get pendingCount(): number {
    return this.pending.size;
  }

  /** Rejects every pending ack — the worker is going away. */
  dispose(): void {
    for (const [id, entry] of this.pending) {
      entry.cancel();
      entry.reject(new Error(`ack link disposed with ${id} pending`));
    }
    this.pending.clear();
  }
}

/**
 * The `tab.sync` batch idempotency key (M51 T2): a stable digest of the
 * batch scope and content, so a redelivered snapshot after a reconnect is
 * recognized as the same upload instead of a duplicate side effect
 * (REQ-023; INV-14). FNV-1a over a canonical field summary — pure and
 * deterministic, no crypto dependency in the worker.
 */
export function tabSyncIdempotencyKey(
  browser: string,
  profileId: string,
  tabs: Array<Record<string, unknown>>,
): string {
  const canonical = tabs
    .map((tab) =>
      [
        typeof tab.tab_id === 'number' ? tab.tab_id : -1,
        typeof tab.status === 'string' ? tab.status : '',
        typeof tab.updated_at_ms === 'number' ? tab.updated_at_ms : 0,
        typeof tab.url === 'string' ? tab.url : '',
      ].join(':'),
    )
    .sort()
    .join('|');
  let hash = 0x811c9dc5;
  const input = `${browser}/${profileId}/${canonical}`;
  for (let i = 0; i < input.length; i++) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return `${browser}/${profileId}/${(hash >>> 0).toString(16)}`;
}

/** Default scheduler over the global timers (fake-timer friendly). */
function defaultSchedule(fn: () => void, delayMs: number): () => void {
  const handle = setTimeout(fn, delayMs);
  return () => clearTimeout(handle);
}
