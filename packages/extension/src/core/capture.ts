/**
 * M132 T1/T2/T4 (`docs/milestones/M132.md`) — the unified capture queue.
 *
 * > **T2.** Replace the global 30 s per-tab limiter with a queue
 * > (concurrency 2) so two ZIPs in one minute both arrive.
 *
 * Every artifact capture — whichever transport performs it — funnels
 * through this queue so the semantics are uniform (INV-14: idempotent,
 * exactly-once user-visible effects):
 *
 * - the idempotency key `(platform, conversation, artifact_id)` (M132 T1)
 *   is claimed **before** the job runs, so a re-sight can never
 *   double-capture;
 * - per-conversation baselines (M39) keep historical artifacts from being
 *   captured when the user switches conversations (A2);
 * - the queue never consults tab visibility (A3: capture works with the
 *   tab hidden/minimized — the probe path is never skipped);
 * - every terminal state is reported as an event with its skip reason
 *   (T4: dedupe, baseline, disabled).
 *
 * All side effects are injected so unit tests drive the queue with the
 * testkit fakes (deterministic, no sleeps — M24 discipline).
 */

/** The plan's skip vocabulary (M132 T4). */
export type CaptureSkipReason = 'dedupe' | 'baseline' | 'disabled' | 'transport_unavailable';

/** Terminal capture states. */
export type CaptureStatus = 'captured' | 'skipped';

/** Transports the capture pipeline can choose per artifact (M132 T3):
 * the `downloads` API for URLs, the page-click transport for declared
 * buttons, the daemon-assisted fetch for allow-listed hosts, and the
 * in-page fetch + chunked relay for the page's own `blob:` URLs. */
export type CaptureTransport = 'browser_downloads' | 'page_click' | 'daemon' | 'page_blob';

/** One normalized capture job flowing through the queue. */
export interface CaptureJob {
  platformId: string;
  conversationId: string;
  /** Stable artifact identity (normalized URL, or click-derived id). */
  artifactId: string;
  /** The direct URL, when the transport is `browser_downloads`. */
  url?: string;
  /** Adapter-declared selectors, when the transport is `page_click`. */
  selectors?: Array<{ selector: string; containerSelector?: string; itemTextPattern?: string }>;
  transport: CaptureTransport;
  /** Tab visibility at enqueue time — recorded, never gating (A3). */
  visible?: boolean;
  tabId?: number;
}

/** One capture-result event (M132 T4): the outcome plus its reason. */
export interface CaptureOutcome {
  status: CaptureStatus;
  /** Absent for `captured`. */
  reason?: CaptureSkipReason;
  /** The idempotency key every report carries. */
  key: string;
  platformId: string;
  conversationId: string;
  artifactId: string;
  transport: CaptureTransport;
}

/** The persisted exactly-once store (MV3-restart safe: backed by storage). */
export interface CaptureSeenStore {
  has(key: string): boolean;
  claim(key: string): void;
}

export interface CaptureQueueDeps {
  /** Performs the capture side effect (downloads API / page click). */
  perform: (job: CaptureJob) => Promise<void>;
  /** Emits the capture-result event (T4) — daemon report, log, both. */
  report: (outcome: CaptureOutcome) => void;
  /** The persisted seen-key store. */
  seen: CaptureSeenStore;
  /** Global + per-platform auto-download gate; defaults to enabled. */
  enabled?: (job: CaptureJob) => boolean;
  /** Transport availability probe; defaults to available. */
  transportAvailable?: (job: CaptureJob) => boolean;
  /** In-flight budget (T2: concurrency 2). */
  maxConcurrent?: number;
}

const DEFAULT_MAX_CONCURRENT = 2;

/** A queued job paired with the promise it must settle. */
interface QueuedCapture {
  job: CaptureJob;
  key: string;
  settle: (outcome: CaptureOutcome) => void;
}

export class CaptureQueue {
  private readonly pending: QueuedCapture[] = [];
  private readonly inflight = new Set<Promise<void>>();
  private readonly baselines = new Map<string, Set<string>>();
  private readonly maxConcurrent: number;

  constructor(private readonly deps: CaptureQueueDeps) {
    this.maxConcurrent = Math.max(1, deps.maxConcurrent ?? DEFAULT_MAX_CONCURRENT);
  }

  /**
   * Registers the pre-existing artifact ids of one conversation (M39): when
   * the content script switches conversations it captures a baseline of the
   * historical artifacts so they are never re-captured (A2).
   */
  registerBaseline(platformId: string, conversationId: string, artifactIds: string[]): void {
    const key = baselineKey(platformId, conversationId);
    const set = this.baselines.get(key) ?? new Set<string>();
    for (const id of artifactIds) set.add(id.trim().toLowerCase());
    // Re-insert so the map's iteration order tracks recency (INV-13: the
    // eviction below always drops the least-recently-switched conversation).
    this.baselines.delete(key);
    this.baselines.set(key, set);
    if (this.baselines.size > 64) {
      const oldest = this.baselines.keys().next().value;
      if (oldest !== undefined) this.baselines.delete(oldest);
    }
  }

  /** Drops one conversation's baseline (tab closed / conversation reset). */
  dropBaseline(platformId: string, conversationId: string): void {
    this.baselines.delete(baselineKey(platformId, conversationId));
  }

  /**
   * Enqueues one capture job. The synchronous gates (disabled, dedupe,
   * baseline, transport) decide immediately and report; otherwise the key
   * is claimed (exactly-once) and the job waits for a concurrency slot (T2).
   */
  enqueue(job: CaptureJob): Promise<CaptureOutcome> {
    const key = this.keyOf(job);

    if (this.deps.enabled?.(job) === false) {
      return this.settled(job, key, 'disabled');
    }
    if (this.deps.seen.has(key)) {
      return this.settled(job, key, 'dedupe');
    }
    if (this.isBaselined(job)) {
      return this.settled(job, key, 'baseline');
    }
    if (!this.transportAvailable(job)) {
      // The seen store is NOT claimed: an unavailable transport is the
      // honest retryable state (INV-15), not a completed capture.
      return this.settled(job, key, 'transport_unavailable');
    }

    // Claim before running: a re-sight while the job is in flight dedupes
    // (INV-14 exactly-once) instead of queueing a second download.
    this.deps.seen.claim(key);

    return new Promise<CaptureOutcome>((settle) => {
      this.pending.push({ job, key, settle });
      this.pump();
    });
  }

  /** Resolves when every in-flight job has settled (test seam). */
  async idle(): Promise<void> {
    while (this.inflight.size > 0) {
      await Promise.all([...this.inflight]);
    }
  }

  /** Transport probe with the available-by-default semantics (T3). */
  private transportAvailable(job: CaptureJob): boolean {
    return this.deps.transportAvailable ? this.deps.transportAvailable(job) : true;
  }

  /** Runs queued jobs while the concurrency budget has free slots (T2). */
  private pump(): void {
    while (this.inflight.size < this.maxConcurrent) {
      const entry = this.pending.shift();
      if (entry === undefined) return;
      const run = this.deps
        .perform(entry.job)
        .then(() => {
          // T4: every terminal state — captured included — is reported.
          const captured = this.outcome(entry, 'captured');
          this.deps.report(captured);
          entry.settle(captured);
        })
        .catch(() => {
          const skipped = this.outcome(entry, 'skipped', 'transport_unavailable');
          this.deps.report(skipped);
          entry.settle(skipped);
        })
        .finally(() => {
          this.inflight.delete(run);
          this.pump();
        });
      this.inflight.add(run);
    }
  }

  private outcome(
    entry: QueuedCapture,
    status: CaptureStatus,
    reason?: CaptureSkipReason,
  ): CaptureOutcome {
    return {
      status,
      ...(reason === undefined ? {} : { reason }),
      key: entry.key,
      platformId: entry.job.platformId,
      conversationId: entry.job.conversationId,
      artifactId: entry.job.artifactId,
      transport: entry.job.transport,
    };
  }

  private keyOf(job: CaptureJob): string {
    const platform = job.platformId.trim().toLowerCase();
    const conversation = job.conversationId.trim().toLowerCase();
    const artifact = job.artifactId.trim().toLowerCase();
    return `${platform}|${conversation}|${artifact}`;
  }

  private isBaselined(job: CaptureJob): boolean {
    const set = this.baselines.get(baselineKey(job.platformId, job.conversationId));
    return set?.has(job.artifactId.trim().toLowerCase()) ?? false;
  }

  private settled(
    job: CaptureJob,
    key: string,
    reason: CaptureSkipReason,
  ): Promise<CaptureOutcome> {
    const outcome: CaptureOutcome = {
      status: 'skipped',
      reason,
      key,
      platformId: job.platformId,
      conversationId: job.conversationId,
      artifactId: job.artifactId,
      transport: job.transport,
    };
    this.deps.report(outcome);
    return Promise.resolve(outcome);
  }
}

function baselineKey(platformId: string, conversationId: string): string {
  return `${platformId.trim().toLowerCase()}|${conversationId.trim().toLowerCase()}`;
}
