/**
 * M132 (`docs/milestones/M132.md`) — unified artifact capture from browsers.
 *
 * The queue is the capture seam the milestone pins; each test quotes the
 * acceptance criterion it encodes:
 *
 * > **A1.** Two ZIPs produced 10 s apart are both captured exactly once.
 * > **A2.** Switching conversations never captures history (M39 regression test).
 * > **A3.** Capture works with the tab hidden/minimized.
 *
 * > **T2.** Replace the global 30 s per-tab limiter with a queue (concurrency 2)
 * > so two ZIPs in one minute both arrive.
 * > **T4.** Report capture results as events with reasons for skips
 * > (dedupe, baseline, disabled).
 */
import { describe, expect, it, vi } from 'vitest';
import {
  CaptureQueue,
  type CaptureJob,
  type CaptureOutcome,
} from '../../src/core/capture';

function job(overrides: Partial<CaptureJob> = {}): CaptureJob {
  return {
    platformId: 'zai',
    conversationId: 'chat-1',
    artifactId: 'https://z.ai/api/task.zip',
    url: 'https://z.ai/api/task.zip',
    transport: 'browser_downloads',
    ...overrides,
  };
}

/** Immediately-resolving capture sink for tests that need no hold. */
function autoSink() {
  const performed: CaptureJob[] = [];
  const perform = vi.fn(async (job: CaptureJob) => {
    performed.push(job);
  });
  return { perform, performed };
}

/** Manual-resolution capture sink: lets a test hold jobs in flight. */
function manualSink() {
  const resolvers: Array<() => void> = [];
  const performed: CaptureJob[] = [];
  const perform = vi.fn(
    (job: CaptureJob) =>
      new Promise<void>((resolve) => {
        performed.push(job);
        resolvers.push(resolve);
      }),
  );
  return {
    perform,
    performed,
    resolveAll: () => {
      while (resolvers.length > 0) resolvers.shift()!();
    },
    /** Drains across microtask boundaries until nothing is in flight. */
    flushAll: async () => {
      for (let round = 0; round < 10; round += 1) {
        while (resolvers.length > 0) resolvers.shift()!();
        await Promise.resolve();
      }
    },
  };
}

/** A fresh in-memory seen store with its claim ledger exposed. */
function memorySeenStore() {
  const claimed: string[] = [];
  return {
    claimed,
    has: (key: string) => claimed.includes(key),
    claim: (key: string) => claimed.push(key),
  };
}

describe('M132 A1 — two ZIPs 10 s apart are both captured exactly once', () => {
  it('captures both artifacts with no 30 s per-tab throttle (T2, concurrency 2)', async () => {
    const sink = manualSink();
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: () => {},
      seen: { has: () => false, claim: () => {} },
    });

    const first = queue.enqueue(job({ artifactId: 'https://z.ai/api/one.zip', url: 'https://z.ai/api/one.zip' }));
    const second = queue.enqueue(job({ artifactId: 'https://z.ai/api/two.zip', url: 'https://z.ai/api/two.zip' }));

    // Concurrency 2: both jobs run without waiting for each other.
    expect(sink.performed).toHaveLength(2);
    sink.resolveAll();
    const outcomes = await Promise.all([first, second]);
    expect(outcomes.map((o) => o.status)).toEqual(['captured', 'captured']);
    expect(sink.perform).toHaveBeenCalledTimes(2);
  });

  it('never performs the same idempotency key twice (exactly-once, INV-14)', async () => {
    const sink = manualSink();
    const claimed: string[] = [];
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: () => {},
      seen: {
        has: (key) => claimed.includes(key),
        claim: (key) => claimed.push(key),
      },
    });

    void queue.enqueue(job());
    const outcome = await queue.enqueue(job());

    expect(sink.perform).toHaveBeenCalledTimes(1);
    expect(outcome).toMatchObject({ status: 'skipped', reason: 'dedupe' });
    sink.resolveAll();
  });
});

describe('M132 A2 — switching conversations never captures history', () => {
  it('skips artifacts present before the conversation baseline (M39)', async () => {
    const sink = autoSink();
    const outcomes: CaptureOutcome[] = [];
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: (outcome) => outcomes.push(outcome),
      seen: { has: () => false, claim: () => {} },
    });

    // The historical ZIPs of the new conversation are registered as its
    // baseline when the content script switches to it (M39 semantics).
    queue.registerBaseline('zai', 'chat-2', ['https://z.ai/api/old.zip']);

    const historical = await queue.enqueue(
      job({ conversationId: 'chat-2', artifactId: 'https://z.ai/api/old.zip', url: 'https://z.ai/api/old.zip' }),
    );
    expect(historical).toMatchObject({ status: 'skipped', reason: 'baseline' });
    expect(sink.perform).not.toHaveBeenCalled();

    // A genuinely new artifact in the same conversation is still captured.
    const fresh = await queue.enqueue(
      job({ conversationId: 'chat-2', artifactId: 'https://z.ai/api/new.zip', url: 'https://z.ai/api/new.zip' }),
    );
    expect(fresh.status).toBe('captured');
  });
});

describe('M132 A3 — capture works with the tab hidden/minimized', () => {
  it('never gates the queue on tab visibility', async () => {
    const sink = autoSink();
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: () => {},
      seen: { has: () => false, claim: () => {} },
    });
    const outcome = await queue.enqueue(job({ visible: false }));
    expect(outcome.status).toBe('captured');
    expect(sink.performed).toHaveLength(1);
  });
});

describe('M132 T4 — capture results are reported as events with skip reasons', () => {
  it('reports disabled when the global auto-download switch is off', async () => {
    const outcomes: CaptureOutcome[] = [];
    const queue = new CaptureQueue({
      perform: autoSink().perform,
      report: (outcome) => outcomes.push(outcome),
      seen: { has: () => false, claim: () => {} },
      enabled: () => false,
    });
    const outcome = await queue.enqueue(job());
    expect(outcome).toMatchObject({ status: 'skipped', reason: 'disabled' });
    expect(outcomes).toHaveLength(1);
  });

  it('reports transport_unavailable without claiming the artifact (retryable)', async () => {
    const sink = manualSink();
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: () => {},
      seen: { has: () => false, claim: () => {} },
      transportAvailable: () => false,
    });
    const outcome = await queue.enqueue(job());
    expect(outcome).toMatchObject({ status: 'skipped', reason: 'transport_unavailable' });
    expect(sink.perform).not.toHaveBeenCalled();
  });

  it('reports every captured job with its idempotency key', async () => {
    const outcomes: CaptureOutcome[] = [];
    const sink = autoSink();
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: (outcome) => outcomes.push(outcome),
      seen: { has: () => false, claim: () => {} },
    });
    await queue.enqueue(job({ conversationId: 'chat-7' }));
    expect(outcomes[0]).toMatchObject({
      status: 'captured',
      key: 'zai|chat-7|https://z.ai/api/task.zip',
    });
  });
});

describe('M132 T3 — the blob transport rides the same queue semantics', () => {
  it('performs a page_blob job through the queue when the probe allows it', async () => {
    const { perform, performed } = autoSink();
    const seen = memorySeenStore();
    const queue = new CaptureQueue({
      perform,
      report: () => {},
      seen,
      transportAvailable: (candidate) =>
        candidate.transport === 'page_blob' ? candidate.tabId != null : true,
    });
    const outcome = await queue.enqueue(
      job({
        artifactId: 'blob:https://chat.z.ai/9f2c-task-zip',
        url: 'blob:https://chat.z.ai/9f2c-task-zip',
        transport: 'page_blob',
        tabId: 7,
      }),
    );
    await queue.idle();
    expect(outcome.status).toBe('captured');
    expect(performed).toHaveLength(1);
    expect(performed[0]?.transport).toBe('page_blob');
  });

  it('honestly skips a page_blob job without a tab (retryable, not claimed)', async () => {
    const { perform } = autoSink();
    const seen = memorySeenStore();
    const reported: CaptureOutcome[] = [];
    const queue = new CaptureQueue({
      perform,
      report: (outcome) => reported.push(outcome),
      seen,
      transportAvailable: (candidate) =>
        candidate.transport === 'page_blob' ? candidate.tabId != null : true,
    });
    const outcome = await queue.enqueue(
      job({
        artifactId: 'blob:https://chat.z.ai/9f2c-task-zip',
        url: 'blob:https://chat.z.ai/9f2c-task-zip',
        transport: 'page_blob',
      }),
    );
    expect(outcome.status).toBe('skipped');
    expect(outcome.reason).toBe('transport_unavailable');
    expect(seen.claimed).not.toContain('zai|chat-1|blob:https://chat.z.ai/9f2c-task-zip');
  });
});

describe('M132 T2 — the queue never exceeds its concurrency budget', () => {
  it('holds the third job until a slot frees (concurrency 2)', async () => {
    const sink = manualSink();
    const queue = new CaptureQueue({
      perform: sink.perform,
      report: () => {},
      seen: { has: () => false, claim: () => {} },
    });
    void queue.enqueue(job({ artifactId: 'a.zip', url: 'a.zip' }));
    void queue.enqueue(job({ artifactId: 'b.zip', url: 'b.zip' }));
    void queue.enqueue(job({ artifactId: 'c.zip', url: 'c.zip' }));
    expect(sink.performed).toHaveLength(2);
    await sink.flushAll();
    await queue.idle();
    expect(sink.perform).toHaveBeenCalledTimes(3);
  });
});
